//! Equicord's XSOverlay: shows Discord's notifications in VR through the
//! XSOverlay program on the same computer.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::HashMap,
   rc::Rc,
};

use base64::{
   Engine as _,
   engine::general_purpose::STANDARD,
};
use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
      sleep,
   },
   http::{
      Method,
      Request,
      fetch,
   },
   json::{
      Kind as JsonKind,
      Value,
   },
   local_sockets::{
      SocketError,
      WebSocket,
      send_datagram,
   },
   log::{
      Level,
      write,
   },
   settings::{
      Field,
      FieldKind,
      Kind,
      define_page,
   },
};
use sunbird_sdk::Event;

mod notify;
mod rules;
mod text;

use notify::{
   CACHE_LAG_MS,
   Channel,
   items,
   on,
   row,
   unsigned,
};
use text::quoted;

const DM: u64 = 1;
const GROUP_DM: u64 = 3;
const PORT: u16 = 42070;
const UDP_PORT: u16 = 42069;
const TEST: &str = "test";
/// The SDK names neither.
const CALL_UPDATE: &str = "CALL_UPDATE";
const SETTINGS_UPDATE: &str = "USER_GUILD_SETTINGS_UPDATE";

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "webSocketPort",
      title = "Web Socket Port",
      description = "Websocket port",
      default = 42070.0
   )]
   web_socket_port:        f64,
   #[setting(
      key = "preferUDP",
      title = "Prefer UDP",
      description = "Enable if you use an older build of XSOverlay unable to connect through \
                     websockets. This setting is ignored on web.",
      default = false
   )]
   prefer_udp:             bool,
   #[setting(
      key = "botNotifications",
      title = "Bot Notifications",
      description = "Allow bot notifications",
      default = false
   )]
   bot_notifications:      bool,
   #[setting(
      key = "serverNotifications",
      title = "Server Notifications",
      description = "Allow server notifications",
      default = true
   )]
   server_notifications:   bool,
   #[setting(
      key = "dmNotifications",
      title = "DM Notifications",
      description = "Allow Direct Message notifications",
      default = true
   )]
   dm_notifications:       bool,
   #[setting(
      key = "groupDmNotifications",
      title = "Group DM Notifications",
      description = "Allow Group DM notifications",
      default = true
   )]
   group_dm_notifications: bool,
   #[setting(
      key = "callNotifications",
      title = "Call Notifications",
      description = "Allow call notifications",
      default = true
   )]
   call_notifications:     bool,
   #[setting(
      key = "pingColor",
      title = "Ping Color",
      description = "User mention color",
      default = "#7289da"
   )]
   ping_color:             String,
   #[setting(
      key = "channelPingColor",
      title = "Channel Ping Color",
      description = "Channel mention color",
      default = "#8a2be2"
   )]
   channel_ping_color:     String,
   #[setting(
      key = "soundPath",
      title = "Sound Path",
      description = "Notification sound (default/warning/error)",
      default = "default"
   )]
   sound_path:             String,
   #[setting(
      key = "timeout",
      title = "Timeout",
      description = "Notification duration (secs)",
      default = 3.0
   )]
   timeout:                f64,
   #[setting(
      key = "lengthBasedTimeout",
      title = "Length Based Timeout",
      description = "Extend duration with message length",
      default = true
   )]
   length_based_timeout:   bool,
   #[setting(
      key = "marks:opacity",
      title = "",
      description = "0,0.1,0.2,0.3,0.4,0.5,0.6,0.7,0.8,0.9,1"
   )]
   _opacity_marks:         (),
   #[setting(
      key = "opacity",
      title = "Opacity",
      description = "Notif opacity",
      min = 0.0,
      max = 1.0,
      step = 0.1,
      default = 1.0
   )]
   opacity:                f64,
   #[setting(
      key = "marks:volume",
      title = "",
      description = "0,0.1,0.2,0.3,0.4,0.5,0.6,0.7,0.8,0.9,1"
   )]
   _volume_marks:          (),
   #[setting(
      key = "volume",
      title = "Volume",
      description = "Volume",
      min = 0.0,
      max = 1.0,
      step = 0.1,
      default = 0.2
   )]
   volume:                 f64,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Message,
   Call,
   Ready,
   Settings,
   Server,
   Connect,
}

thread_local! {
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static SOCKET: RefCell<Option<Rc<WebSocket>>> = const { RefCell::new(None) };
   /// Counts the connections begun, so a slow one never replaces a newer one.
   static STARTS: Cell<u64> = const { Cell::new(0) };
}

/// Connects to XSOverlay anew.
async fn start() -> Result<Rc<WebSocket>, String> {
   let turn = STARTS.get() + 1;
   STARTS.set(turn);
   SOCKET.set(None);
   let port = Options::load().web_socket_port;
   let port = if port.fract() == 0.0 && (1.0..=65535.0).contains(&port) {
      port as u16
   } else {
      PORT
   };
   let socket = WebSocket::connect(port, "/?client=Equicord".to_owned())
      .await
      .map(Rc::new)
      .map_err(String::from)?;
   if STARTS.get() == turn {
      SOCKET.set(Some(Rc::clone(&socket)));
   }
   Ok(socket)
}

struct Notification {
   title:   String,
   content: String,
   /// A picture in Base64, `None` for XSOverlay's own.
   icon:    Option<String>,
   source:  &'static str,
}

impl Notification {
   fn fields(&self, options: &Options) -> String {
      let Self {
         title,
         content,
         icon,
         source,
      } = self;
      let timeout = if options.length_based_timeout {
         f64::from(text::timeout(content))
      } else {
         options.timeout
      };
      format!(
         r#""type":1,"timeout":{timeout},"height":{},"opacity":{},"volume":{},"audioPath":{},"title":{},"content":{},"useBase64Icon":{},"icon":{},"sourceApp":"{source}""#,
         text::height(content),
         options.opacity,
         options.volume,
         quoted(&options.sound_path),
         quoted(title),
         quoted(content),
         icon.is_some(),
         quoted(icon.as_deref().unwrap_or("default")),
      )
   }

   async fn send(&self) {
      if let Err(err) = self.try_send().await {
         write(Level::Error, &format!("sending to XSOverlay: {err}"));
      }
   }

   async fn try_send(&self) -> Result<(), String> {
      let options = Options::load();
      let fields = self.fields(&options);
      if options.prefer_udp {
         let bytes = format!(r#"{{{fields},"messageType":1}}"#).into_bytes();
         return send_datagram(UDP_PORT, bytes).await.map_err(String::from);
      }
      let message = format!(
         r#"{{"sender":"Vencord","target":"xsoverlay","command":"SendNotification","jsonData":{},"rawData":null}}"#,
         quoted(&format!("{{{fields}}}"))
      );
      let open = SOCKET.with_borrow(Clone::clone);
      if let Some(socket) = open {
         match socket.send(message.clone()).await {
            Err(SocketError::Closed) => {},
            sent => return sent.map_err(String::from),
         }
      }
      start().await?.send(message).await.map_err(String::from)
   }
}

async fn send_other(content: &str, title: String) {
   Notification {
      title,
      content: content.to_owned(),
      icon: None,
      source: "Equicord",
   }
   .send()
   .await;
}

fn text_of(value: &Value, key: &str) -> String {
   value.get(key).and_then(|found| found.text()).unwrap_or_default()
}

async fn username(user: u64) -> Option<String> {
   let user = row(
      "SELECT CAST(v AS TEXT) FROM users WHERE k = ? LIMIT 1",
      format!("{user:020}"),
   )
   .await?;
   user.get("username")?.text()
}

async fn server_name(guild: u64) -> String {
   let server = row(
      "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? LIMIT 1",
      format!("{guild:020}"),
   )
   .await;
   server.map_or_else(String::new, |server| {
      text_of(&server.get("properties").unwrap_or(server), "name")
   })
}

/// The name of a role and its color, `None` for a role without one.
async fn role(guild: u64, id: u64) -> Option<(String, Option<u64>)> {
   let own = row(
      "SELECT CAST(v AS TEXT) FROM roles WHERE k = ? LIMIT 1",
      format!("{guild:020}:{id:020}"),
   )
   .await;
   let found = match own {
      Some(role) => role,
      // Older builds keep the roles with their server.
      None => {
         let roles = row(
            "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? LIMIT 1",
            format!("{guild:020}"),
         )
         .await?
         .get("roles")?;
         let roles = if roles.kind() == JsonKind::Object {
            roles.entries().into_iter().map(|(_, role)| role).collect()
         } else {
            roles.items()
         };
         roles.into_iter().find(|role| unsigned(role, "id") == Some(id))?
      },
   };
   let color = unsigned(&found, "color")
      .or_else(|| unsigned(&found.get("colors")?, "primary_color"))
      .filter(|color| *color != 0);
   Some((text_of(&found, "name"), color))
}

fn bare(color: &str) -> String {
   color.replace('#', "").trim().to_owned()
}

/// The title and words of the notification for `message`.
async fn words(message: &Value, channel: &Channel, options: &Options) -> (String, String) {
   let author = message.get("author").map_or_else(String::new, |author| text_of(&author, "username"));
   let mut title = match (channel.kind, channel.guild) {
      (DM, _) => author.trim().to_owned(),
      (GROUP_DM, _) => format!("{author} ({})", channel.name.trim()),
      (_, Some(guild)) => format!("{author} ({}, #{})", server_name(guild).await, channel.name),
      _ => String::new(),
   };
   let there = |key: &str| message.get(key).filter(|found| found.kind() != JsonKind::Null);
   if there("referenced_message").is_some() {
      title.push_str(" (reply)");
   }

   let said = text_of(message, "content");
   let mut content = said.clone();
   if !items(message, "embeds").is_empty() {
      content.push_str(" [embed] ");
      if said.is_empty() {
         content = "sent message embed(s)".to_owned();
      }
   }
   if there("sticker_items").is_some() {
      content.push_str(" [sticker] ");
      if said.is_empty() {
         content = "sent a sticker".to_owned();
      }
   }
   let (images, files): (Vec<_>, Vec<_>) = items(message, "attachments")
      .into_iter()
      .partition(|file| text_of(file, "content_type").starts_with("image"));
   for image in images {
      content.push_str(&format!(" [image: {}] ", text_of(&image, "filename")));
   }
   for file in files {
      content.push_str(&format!(" [attachment: {}] ", text_of(&file, "filename")));
   }

   let ping = bare(&options.ping_color);
   let mentions = items(message, "mentions");
   if !mentions.is_empty() {
      let mut names = mentions
         .iter()
         .filter_map(|user| Some((unsigned(user, "id")?, text_of(user, "username"))))
         .collect::<HashMap<_, _>>();
      for user in text::users_in(&content) {
         if !names.contains_key(&user)
            && let Some(name) = username(user).await
         {
            names.insert(user, name);
         }
      }
      content = text::name_users(&content, &ping, |user| {
         names.get(&user).cloned().unwrap_or_else(|| "unknown-user".to_owned())
      });
   }
   if let Some(guild) = channel.guild {
      for id in items(message, "mention_roles").iter().filter_map(Value::unsigned) {
         let Some((name, color)) = role(guild, id).await else {
            continue;
         };
         let color = color.map_or_else(|| ping.clone(), |color| format!("{color:06x}"));
         content = content.replacen(
            &format!("<@&{id}>"),
            &format!("<b><color=#{color}>@{name}</color></b>"),
            1,
         );
      }
   }
   content = text::name_emoji(&content);
   let mut names = HashMap::new();
   for id in text::channels_in(&content) {
      if let Some(found) = Channel::find(id).await {
         names.insert(id, found.name);
      }
   }
   content = text::name_channels(&content, &bare(&options.channel_ping_color), |id| {
      names.get(&id).cloned()
   });
   (title, content)
}

/// Unlike its name, the server switch also lets a DM through while that for
/// DMs is off, as in the original.
const fn ignored(kind: u64, options: &Options) -> bool {
   if kind == DM && options.dm_notifications || kind == GROUP_DM && options.group_dm_notifications {
      return false;
   }
   !options.server_notifications
}

/// The author's avatar in Base64.
async fn avatar(author: &Value) -> Result<String, String> {
   let id = unsigned(author, "id").ok_or("no author")?;
   let url = author.get("avatar").and_then(|avatar| avatar.text()).map_or_else(
      || {
         let pick = match unsigned(author, "discriminator") {
            None | Some(0) => (id >> 22) % 6,
            Some(number) => number % 5,
         };
         format!("https://cdn.discordapp.com/embed/avatars/{pick}.png")
      },
      |avatar| format!("https://cdn.discordapp.com/avatars/{id}/{avatar}.webp?size=128"),
   );
   let answer = fetch(Request {
      method: Method::Get,
      url,
      headers: Vec::new(),
      body: None,
   })
   .await
   .map_err(|err| format!("{err:?}"))?;
   if !(200..300).contains(&answer.status) {
      return Err(format!("HTTP {}", answer.status));
   }
   Ok(STANDARD.encode(answer.body))
}

async fn message_created(message: &Value) {
   let options = Options::load();
   let Some(author) = message.get("author") else {
      return;
   };
   if on(&author, "bot") && !options.bot_notifications {
      return;
   }
   let Some(channel) = notify::notified(message).await else {
      return;
   };
   if ignored(channel.kind, &options) {
      return;
   }
   let (title, content) = words(message, &channel, &options).await;
   let icon = avatar(&author)
      .await
      .inspect_err(|err| write(Level::Error, &format!("reading the avatar: {err}")))
      .ok();
   Notification {
      title,
      content,
      icon,
      source: "Vencord",
   }
   .send()
   .await;
}

async fn call_updated(call: &Value) {
   let me = current_user();
   let rings = items(call, "ringing").iter().any(|user| user.unsigned() == me && me.is_some());
   if !rings || !Options::load().call_notifications {
      return;
   }
   let Some(id) = unsigned(call, "channel_id") else {
      return;
   };
   let Some(channel) = Channel::find(id).await else {
      return;
   };
   let mut name = channel.name;
   if name.is_empty()
      && let [other] = channel.others[..]
   {
      name = username(other).await.unwrap_or_default();
   }
   send_other("Incoming call", format!("{name} is calling you...")).await;
}

struct XsOverlay;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, discord_read, http, local_sockets],
   tags: Hook,
   description: "Forwards discord notifications to XSOverlay, for easy viewing in VR",
   version: "1.0.1",
   min_sunbird: "2026.12.24.1700",
   author: "Nyako",
)]
impl Plugin for XsOverlay {
   async fn init() -> Result<(), String> {
      let mut page = vec![
         Field {
            key:         "row:test".to_owned(),
            title:       String::new(),
            description: None,
            kind:        FieldKind::Notice(false),
         },
         Field {
            key:         TEST.to_owned(),
            title:       "Send test notification".to_owned(),
            description: Some("primary".to_owned()),
            kind:        FieldKind::Basic(Kind::Button(None)),
         },
      ];
      page.extend(Options::specs());
      define_page(&page);

      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = vec![
         subscribe(Hook::Message.into(), Event::MessageCreate.name(), all)?,
         subscribe(Hook::Ready.into(), Event::Ready.name(), all)?,
         subscribe(Hook::Settings.into(), SETTINGS_UPDATE, all)?,
      ];
      for (hook, event) in [(Hook::Call, CALL_UPDATE), (Hook::Server, "GUILD_UPDATE")] {
         match subscribe(hook.into(), event, all) {
            Ok(hook) => hooks.push(hook),
            Err(err) => write(Level::Warn, &format!("{event}: {}", err.name())),
         }
      }
      HOOKS.set(hooks);
      defer(Hook::Connect.into(), 0);
      Ok(())
   }

   async fn deferred(tag: Hook, _id: u64) {
      if tag == Hook::Connect {
         if let Err(err) = start().await {
            write(Level::Warn, &format!("connecting to XSOverlay: {err}"));
         }
         return;
      }
      sleep(CACHE_LAG_MS).await;
      notify::forget();
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let json = payload.json();
      match tag {
         Hook::Message => message_created(&json).await,
         Hook::Call => call_updated(&json).await,
         // The settings may have changed on another device meanwhile.
         Hook::Ready => {
            notify::forget();
            defer(Hook::Ready.into(), 0);
         },
         Hook::Settings => notify::update(&json).await,
         Hook::Server => {
            if let Some(guild) = unsigned(&json, "id") {
               notify::set_default(Some(guild), unsigned(&json, "default_message_notifications"));
            }
         },
         Hook::Connect => {},
      }
   }

   async fn account_switched(_user: u64) {
      notify::forget();
   }

   async fn setting_changed(key: OptionsKey, _settings: Options) {
      if matches!(key, OptionsKey::WebSocketPort)
         && let Err(err) = start().await
      {
         write(Level::Warn, &format!("connecting to XSOverlay: {err}"));
      }
   }

   async fn setting_pressed(key: String) {
      if key == TEST {
         send_other(
            "This is a test notification! explode",
            "Hello from Vendor!".to_owned(),
         )
         .await;
      }
   }
}
