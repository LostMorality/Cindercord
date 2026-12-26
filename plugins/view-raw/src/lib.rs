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
      find_message,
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
      Dialog,
      DialogSize,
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
      open_dialog,
      toast,
   },
};
use sunbird_sdk::{
   ComposerKind,
   MenusKind,
   ProfileKind,
   Surface,
};

const LABEL: &str = "View Raw";
/// Users' fields the original's Strip Sensitive Data takes out.
const SENSITIVE: [&str; 4] = ["email", "phone", "storeCountry", "personalConnectionId"];
/// The rows' icon on phones, whose menus only draw Discord's own.
const ROW_ICON: &str = "AngleBrackets";
const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path d="M12.9297 3.25007C12.7343 3.05261 12.4154 3.05226 12.2196 3.24928L11.5746 3.89824C11.3811 4.09297 11.3808 4.40733 11.5739 4.60245L16.5685 9.64824C16.7614 9.84309 16.7614 10.1569 16.5685 10.3517L11.5739 15.3975C11.3808 15.5927 11.3811 15.907 11.5746 16.1017L12.2196 16.7507C12.4154 16.9477 12.7343 16.9474 12.9297 16.7499L19.2604 10.3517C19.4532 10.1568 19.4532 9.84314 19.2604 9.64832L12.9297 3.25007Z"/><path d="M8.42616 4.60245C8.6193 4.40733 8.61898 4.09297 8.42545 3.89824L7.78047 3.24928C7.58466 3.05226 7.26578 3.05261 7.07041 3.25007L0.739669 9.64832C0.5469 9.84314 0.546901 10.1568 0.739669 10.3517L7.07041 16.7499C7.26578 16.9474 7.58465 16.9477 7.78047 16.7507L8.42545 16.1017C8.61898 15.907 8.6193 15.5927 8.42616 15.3975L3.43155 10.3517C3.23869 10.1569 3.23869 9.84309 3.43155 9.64824L8.42616 4.60245Z"/></svg>"#;
/// The host's name for whichever Copy ID row a menu has.
const COPY_ID: &str = "copy-id";
const GUILD_ROW: &str = "vc-view-guild-raw";
const ROLE_ROW: &str = "vc-view-role-raw";
const PROFILE_ROW: &str = "vc-view-profile-raw";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Root,
   CopyRaw,
   CopyJson,
   /// The message hover bar's button.
   Hover,
   /// The rows on people, channels and servers.
   Menu,
   GuildRows,
   GuildPressed,
   RoleRows,
   RolePressed,
   ProfileRows,
   ProfilePressed,
   /// A right click on the hover bar's button.
   HoverContext,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Click {
   #[choice(value = "Left", label = "Left Click to view the raw content.")]
   Left,
   #[choice(value = "Right", label = "Right click to view the raw content.")]
   Right,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "clickMethod",
      title = "Click Method",
      description = "Change the button to view the raw content/data of any message.",
      default = Click::Left
   )]
   click_method: Click,
   #[setting(
      key = "messageContextMenu",
      title = "Message Context Menu",
      description = "Show in message context menu",
      default = false
   )]
   message_menu: bool,
   #[setting(
      key = "sortKeys",
      title = "Sort Keys",
      description = "Alphabetically sort the keys of the raw data.",
      default = true
   )]
   sort_keys:    bool,
   #[setting(
      key = "stripSensitiveData",
      title = "Strip Sensitive Data",
      description = "Remove sensitive data from the raw data, such as your email and phone number.",
      default = true
   )]
   strip:        bool,
}

struct Page {
   _mounted: Mounted,
   raw:      Option<String>,
   json:     String,
   /// What the dialog is about, as its texts name it: `Message`, `User`.
   what:     &'static str,
}

#[derive(Default)]
struct Held {
   hover:     Option<HoverAction>,
   context:   Option<Listener>,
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

fn text_node(value: &str, style: TextStyle, tag: u32) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Text(Text {
         value: value.to_owned(),
         style,
         color: None,
      }),
   )
}

fn button(label: &str, tag: Hook) -> Result<Node, UiError> {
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
}

/// Where `key` goes among others: symbols, digits and letters in turn, and a
/// small letter before its capital.
fn order(key: &str) -> (Vec<(u8, char)>, Vec<bool>) {
   let place = |letter: char| {
      let class = if letter.is_alphabetic() {
         2
      } else {
         u8::from(letter.is_numeric())
      };
      (class, letter.to_lowercase().next().unwrap_or(letter))
   };
   (
      key.chars().map(place).collect(),
      key.chars().map(char::is_uppercase).collect(),
   )
}

fn new_line(out: &mut String, depth: usize) {
   out.push('\n');
   out.push_str(&"    ".repeat(depth));
}

/// Writes `value` as JSON indented by four spaces, with `sort` its keys in
/// order.
fn pretty(value: &Value, sort: bool, depth: usize, out: &mut String) {
   match value.kind() {
      Kind::Object => {
         let mut entries = value.entries();
         if sort {
            entries.sort_by_cached_key(|(key, _)| order(key));
         }
         out.push('{');
         for (index, (key, value)) in entries.iter().enumerate() {
            if index > 0 {
               out.push(',');
            }
            new_line(out, depth + 1);
            out.push_str(&key.to_json());
            out.push_str(": ");
            pretty(value, sort, depth + 1, out);
         }
         if !entries.is_empty() {
            new_line(out, depth);
         }
         out.push('}');
      },
      Kind::Array => {
         let items = value.items();
         out.push('[');
         for (index, item) in items.iter().enumerate() {
            if index > 0 {
               out.push(',');
            }
            new_line(out, depth + 1);
            pretty(item, sort, depth + 1, out);
         }
         if !items.is_empty() {
            new_line(out, depth);
         }
         out.push(']');
      },
      _ => out.push_str(&value.to_text()),
   }
}

/// Opens the JSON of a message, with its text above it, or of anything else.
fn show_data(what: &'static str, data: &Value, raw: Option<String>) -> Result<(), UiError> {
   let mut json = String::new();
   pretty(data, Options::load().sort_keys, 0, &mut json);

   let root = Node::create(
      u32::from(Hook::Root),
      &Component::Column(stack(Space::Sm, Align::Stretch)),
   )?;
   if let Some(raw) = &raw {
      root.insert(
         &text_node("Message Content", TextStyle::Heading, 201)?,
         None,
      );
      root.insert(&text_node(raw, TextStyle::Code, 202)?, None);
      root.insert(&text_node("Message Data", TextStyle::Heading, 203)?, None);
   }
   let code = text_node(&json, TextStyle::Code, 204)?;
   code.set_code_highlight(true)?;
   root.insert(&code, None);

   let footer = Node::create(
      100,
      &Component::Row(Stack {
         wrap: true,
         ..stack(Space::Sm, Align::Center)
      }),
   )?;
   footer.insert(&button(&format!("Copy {what} Data"), Hook::CopyJson)?, None);
   if raw.is_some() {
      footer.insert(&button("Copy Raw Content", Hook::CopyRaw)?, None);
   }

   PAGE.set(None);
   let mounted = open_dialog(
      &Dialog {
         title:    format!("Raw {what} Data"),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      Some(&footer),
   )?;
   PAGE.set(Some(Page {
      _mounted: mounted,
      raw,
      json,
      what,
   }));
   Ok(())
}

fn report(shown: Result<(), UiError>) {
   if let Err(err) = shown {
      write(
         Level::Warn,
         &format!("view-raw: the dialog did not open: {}", err.name()),
      );
   }
}

/// Opens message `found` without what a message logger adds to it.
fn show_message(found: &Value) {
   // The host's own copy can't be changed.
   let Some(message) = Value::parse(&found.to_text()) else {
      return;
   };
   if let Some(author) = message.get("author") {
      strip(&author);
      message.set("author", &author.to_text());
   }
   for key in ["editHistory", "deleted", "firstEditTimestamp"] {
      message.remove(key);
   }
   if let Some(attachments) = message.get("attachments") {
      let files = attachments
         .items()
         .iter()
         .map(|file| {
            file.remove("deleted");
            file.to_text()
         })
         .collect::<Vec<_>>();
      message.set("attachments", &format!("[{}]", files.join(",")));
   }
   report(show_data("Message", &message, content(&message)));
}

/// The text of message `found`, if it has any.
fn content(found: &Value) -> Option<String> {
   found
      .get("content")
      .and_then(|content| content.text())
      .filter(|content| !content.is_empty())
}

/// Copies the text of message `found`, or of the one it forwards.
fn copy_message(found: &Value) {
   let forwarded = found
      .get("message_snapshots")
      .and_then(|list| list.items().into_iter().next())
      .and_then(|snapshot| snapshot.get("message"));
   let Some(content) = content(forwarded.as_ref().unwrap_or(found)) else {
      toast("Can't copy empty message.");
      return;
   };
   copy(&content);
   toast("Copied to clipboard!");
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
   report(show_data(what, data, None));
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

/// Takes the sensitive fields out of `user`, unless they are to stay.
fn strip(user: &Value) {
   if Options::load().strip {
      for key in SENSITIVE {
         user.remove(key);
      }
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

async fn show_role(guild: u64, role: u64) {
   let data = cached(
      "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? LIMIT 1",
      vec![format!("{guild:020}")],
   )
   .await;
   // A list, or an object by id.
   let roles = data.and_then(|data| data.get("roles"));
   let within = roles.and_then(|roles| {
      roles
         .items()
         .into_iter()
         .chain(roles.entries().into_iter().map(|(_, role)| role))
         .find(|found| found.get("id").and_then(|id| id.unsigned()) == Some(role))
   });
   // Some builds keep a server's roles in a table of their own.
   let data = match within {
      Some(data) => Some(data),
      None => {
         cached(
            "SELECT CAST(v AS TEXT) FROM roles WHERE k = ? LIMIT 1",
            vec![format!("{guild:020}:{role:020}")],
         )
         .await
      },
   };
   tell("Role", data.as_ref());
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

fn on_phone() -> bool {
   matches!(running_on(), Platform::Android | Platform::Ios)
}

fn row() -> Choice {
   Choice {
      label:  LABEL.to_owned(),
      icon:   Some(if on_phone() {
         Icon::Mana(ROW_ICON.to_owned())
      } else {
         Icon::Svg(ICON.to_owned())
      }),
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

/// Listens for right clicks on the hover bar's button, `None` where the client
/// doesn't tell them.
fn listen_context(tag: u32) -> Option<Listener> {
   listen(
      tag,
      Surface::Composer.name(),
      ComposerKind::ButtonContext.name(),
      r#"{"place":"message"}"#,
   )
   .ok()
}

/// Puts up the hover bar's button, named after what a click on it does.
fn sync_hover(method: Click) {
   HELD.with_borrow_mut(|held| {
      held.hover = None;
      if held.context.is_none() {
         held.context = listen_context(Hook::HoverContext.into());
      }
      let label = match (method, held.context.is_some()) {
         (Click::Left, true) => "View Raw (Left Click) / Copy Raw (Right Click)",
         (Click::Right, true) => "Copy Raw (Left Click) / View Raw (Right Click)",
         (Click::Left, false) => "View Raw (Left Click)",
         (Click::Right, false) => "Copy Raw (Left Click)",
      };
      match add_hover_button(Hook::Hover.into(), &HoverButton {
         row:         Choice {
            label:  label.to_owned(),
            icon:   Some(Icon::Svg(ICON.to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: false,
      }) {
         Ok(button) => held.hover = Some(button),
         Err(err) => {
            write(
               Level::Info,
               &format!("view-raw: no hover bar button: {}", err.name()),
            )
         },
      }
   });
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
   let role = listen_pair(Surface::Menus, r#"{"target":"role"}"#, [
      (Hook::RoleRows, MenusKind::Rows.name()),
      (Hook::RolePressed, MenusKind::Pressed.name()),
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
      held.listeners = guild.into_iter().chain(role).chain(profile).flatten().collect();
   });
}

/// Shows or copies a message whose hover bar button was clicked.
fn hovered(message: &Message, copies: bool) {
   let found = message.json();
   if found.kind() != Kind::Object {
      toast("Message is not cached, nothing to show");
   } else if copies {
      copy_message(&found);
   } else {
      show_message(&found);
   }
}

struct ViewRaw;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [gateway, discord_read, surfaces],
   tags: Hook,
   description: "Copy and view the raw content/data of any message, channel or guild",
   version: "1.4.0",
   min_sunbird: "2026.12.25.1200",
   author: "cmdr-chara",
)]
impl Plugin for ViewRaw {
   async fn init() -> Result<(), String> {
      let options = Options::load();
      sync_hover(options.click_method);
      sync_message_row(options.message_menu).map_err(|err| err.name())?;
      if !on_phone() {
         add_rows();
      }
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      if matches!(key, OptionsKey::ClickMethod) {
         sync_hover(options.click_method);
      }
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
               r#"[{{"id":"{GUILD_ROW}","label":"{LABEL}","icon":{},"group":["{COPY_ID}","above-last"]}}]"#,
               ICON.to_json()
            ))
         },
         Hook::RoleRows => {
            Some(format!(
               r#"[{{"id":"{ROLE_ROW}","label":"{LABEL}","icon":{}}}]"#,
               ICON.to_json()
            ))
         },
         Hook::ProfileRows => {
            Some(format!(
               r#"[{{"id":"{PROFILE_ROW}","label":"{LABEL}","icon":{}}}]"#,
               ICON.to_json()
            ))
         },
         _ => None,
      }
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      let Some(pressed) = Value::parse(&payload) else {
         return;
      };
      let id = pressed.get("id").and_then(|id| id.text());
      match tag {
         Hook::HoverContext => {
            let right = pressed.get("mouse").and_then(|mouse| mouse.text()).as_deref() == Some("right");
            let message = pressed.get("message").and_then(|message| message.unsigned());
            if let Some(id) = message.filter(|_| right)
               && let Some(message) = find_message(id).await
            {
               hovered(&message, Options::load().click_method == Click::Left);
            }
         },
         Hook::GuildPressed if id.as_deref() == Some(GUILD_ROW) => {
            if let Some(guild) = pressed
               .get("context")
               .and_then(|context| context.get("guild_id")?.unsigned())
            {
               show_guild(guild).await;
            }
         },
         Hook::RolePressed if id.as_deref() == Some(ROLE_ROW) => {
            let context = pressed.get("context");
            let read = |key| context.as_ref()?.get(key)?.unsigned();
            let guild = read("guild_id").or_else(|| current_place().guild);
            if let (Some(guild), Some(role)) = (guild, read("role_id")) {
               show_role(guild, role).await;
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
                  toast("Content copied to clipboard!");
               }
            },
            Hook::CopyJson => {
               copy(&page.json);
               toast(&format!("{} data copied to clipboard!", page.what));
            },
            _ => {},
         }
      });
   }

   async fn message_action(tag: Hook, _child: Option<u32>, message: &Message) {
      hovered(
         message,
         tag == Hook::Hover && Options::load().click_method == Click::Right,
      );
   }
}
