//! Port of Equicord's JumpTo by Samwich and thororen.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/jumpTo

use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
   discord::{
      RequestError,
      get,
   },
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
      sleep,
   },
   json::Value,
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
      call,
      listen,
   },
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      MessageAction,
      add_menu_action,
      add_message_action,
      current_place,
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   Event,
   MenusKind,
   MenusOp,
   NoticesOp,
   Surface,
   ToastKind,
   toast_args,
};

const DM: u64 = 1;
const GROUP_DM: u64 = 3;
/// Discord writes a change to its cache within a few seconds.
const CACHE_LAG_MS: u32 = 5_000;
const FIRST: &str = "Jump To First Message";
const LAST: &str = "Jump To Last Message";
const ROW_FIRST: &str = "vc-jump-to-first";
const ROW_LAST: &str = "vc-jump-to-last";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   ChannelFirst,
   ChannelLast,
   UserFirst,
   UserLast,
   AuthorFirst,
   AuthorLast,
   Ready,
   Created,
   Deleted,
   PersonJoined,
   PersonLeft,
   MenuRows,
   MenuPressed,
}

/// The account's private channels. A person's menu is asked about its rows
/// where the cache can't be read, so these are kept ready.
#[derive(Default)]
struct Private {
   /// DM channels by the person they are with.
   direct: HashMap<u64, u64>,
   /// The people in each group DM.
   groups: HashMap<u64, Vec<u64>>,
}

impl Private {
   fn add(&mut self, channel: &Value) {
      let Some(id) = unsigned(channel, "id") else {
         return;
      };
      let people = recipients(channel);
      match unsigned(channel, "type") {
         Some(DM) => {
            if let Some(&user) = people.first() {
               self.direct.entry(user).or_insert(id);
            }
         },
         Some(GROUP_DM) => {
            self.groups.insert(id, people);
         },
         _ => {},
      }
   }

   fn remove(&mut self, channel: u64) {
      self.direct.retain(|_, known| *known != channel);
      self.groups.remove(&channel);
   }

   fn person(&mut self, event: &Value, joined: bool) {
      let user = event.get("user").and_then(|user| unsigned(&user, "id"));
      if let (Some(channel), Some(user)) = (unsigned(event, "channel_id"), user)
         && let Some(people) = self.groups.get_mut(&channel)
      {
         people.retain(|known| *known != user);
         if joined {
            people.push(user);
         }
      }
   }
}

thread_local! {
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   static PRIVATE: RefCell<Private> = RefCell::new(Private::default());
   /// Counts the reads of the private channels, so one that an account switch
   /// overtook never replaces the newer one's.
   static LEARNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn recipients(channel: &Value) -> Vec<u64> {
   if let Some(ids) = channel.get("recipient_ids") {
      return ids.items().iter().filter_map(Value::unsigned).collect();
   }
   channel
      .get("recipients")
      .map(|people| {
         people
            .items()
            .iter()
            .filter_map(|person| unsigned(person, "id"))
            .collect()
      })
      .unwrap_or_default()
}

async fn channels(condition: String) -> Vec<Value> {
   match sql(
      format!("SELECT CAST(v AS TEXT) FROM channels WHERE {condition}"),
      Vec::new(),
   )
   .await
   {
      Ok(found) => {
         found
            .rows
            .iter()
            .filter_map(|row| {
               match row.first()? {
                  Cell::Text(text) => Value::parse(text),
                  _ => None,
               }
            })
            .collect()
      },
      Err(err) => {
         write(Level::Warn, &format!("reading channels: {err}"));
         Vec::new()
      },
   }
}

async fn learn_private() {
   let turn = LEARNS.get() + 1;
   LEARNS.set(turn);
   let found = channels(format!(
      "json_extract(CAST(v AS TEXT), '$.type') IN ({DM}, {GROUP_DM})"
   ))
   .await;
   if LEARNS.get() != turn {
      return;
   }
   let mut private = Private::default();
   for channel in &found {
      private.add(channel);
   }
   PRIVATE.set(private);
}

/// Where a jump goes.
#[derive(Clone, Copy)]
struct Target {
   guild:   Option<u64>,
   channel: u64,
}

impl Target {
   fn jump(self, message: u64) {
      let guild = self
         .guild
         .map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
      let url = format!("discord://-/channels/{guild}/{}/{message}", self.channel);
      if let Err(err) = open_url(&url) {
         write(Level::Warn, &format!("opening message: {}", err.name()));
      }
   }

   fn jump_to_first(self) {
      self.jump(0);
   }

   async fn jump_to_last(self) {
      match read(format!("/channels/{}/messages?limit=1", self.channel)).await {
         Ok(messages) => {
            if let Some(id) = messages
               .items()
               .first()
               .and_then(|message| unsigned(message, "id"))
            {
               self.jump(id);
            }
         },
         Err(err) => write(Level::Warn, &format!("reading the last message: {err}")),
      }
   }
}

async fn read(path: String) -> Result<Value, String> {
   let response = get(path).await.map_err(|err| {
      match err {
         RequestError::NoSessionYet => "not signed in yet",
         RequestError::BadPath => "bad request path",
         RequestError::Network => "network error",
      }
      .to_owned()
   })?;
   if !(200..300).contains(&response.status) {
      return Err(format!("HTTP {}", response.status));
   }
   Value::parse(&response.body).ok_or_else(|| "not JSON".to_owned())
}

/// A toast that looks like `kind`, or a plain one where the client has no others.
fn show(kind: ToastKind, text: &str) {
   if call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(text, kind),
   )
   .is_err()
   {
      toast(text);
   }
}

async fn jump_to_author(guild: u64, channel: u64, author: u64, first: bool) {
   let order = if first { "asc" } else { "desc" };
   let path = format!(
      "/guilds/{guild}/messages/search?author_id={author}&channel_id={channel}&sort_by=timestamp&\
       sort_order={order}"
   );
   let found = match read(path).await {
      Ok(found) => found,
      Err(err) => {
         write(Level::Warn, &format!("searching messages: {err}"));
         show(ToastKind::Critical, "Failed to search for messages.");
         return;
      },
   };
   let message = found
      .get("messages")
      .and_then(|groups| groups.items().into_iter().next())
      .and_then(|group| group.items().into_iter().next())
      .and_then(|message| unsigned(&message, "id"));
   match message {
      Some(id) => {
         Target {
            guild: Some(guild),
            channel,
         }
         .jump(id);
      },
      None => show(ToastKind::Critical, "No messages found from this user in this channel."),
   }
}

async fn channel(id: u64) -> Option<Value> {
   channels(format!("k LIKE '%{id:020}' LIMIT 1"))
      .await
      .into_iter()
      .next()
}

/// The channel a channel menu's rows act on: the post open from a forum, else
/// the channel itself.
async fn channel_target(id: u64) -> Target {
   let place = current_place();
   let Some(found) = channel(id).await else {
      return Target {
         guild:   place.guild,
         channel: id,
      };
   };
   let guild = unsigned(&found, "guild_id");
   if matches!(unsigned(&found, "type"), Some(15 | 16))
      && let Some(open) = place.channel.filter(|open| *open != id)
      && let Some(post) = channel(open).await
      && matches!(unsigned(&post, "type"), Some(10..=12))
      && unsigned(&post, "parent_id") == Some(id)
   {
      return Target {
         guild:   unsigned(&post, "guild_id").or(guild),
         channel: open,
      };
   }
   Target { guild, channel: id }
}

/// The DM or group DM a person's menu was opened in, none in a server. Without
/// a known `location` it goes by the open channel and the person's DM.
fn private_target(user: u64, location: Option<&str>) -> Option<Target> {
   let place = current_place();
   let open = place.channel.filter(|_| place.guild.is_none());
   let direct = || PRIVATE.with_borrow(|private| private.direct.get(&user).copied());
   let me = current_user() == Some(user);
   let channel = match location {
      Some(
         "GuildUserContextMenu"
         | "GuildChannelUserContextMenu"
         | "GuildVoiceUserContextMenu"
         | "ThreadUserContextMenu",
      ) => None,
      Some("GroupDMUserContextMenu") => open,
      Some("DMUserContextMenu") if me => open,
      Some("DMUserContextMenu") => direct().or(open),
      _ if place.guild.is_some() => None,
      _ => {
         let here = open.filter(|open| {
            me || PRIVATE.with_borrow(|private| {
               private
                  .groups
                  .get(open)
                  .is_some_and(|people| people.contains(&user))
            })
         });
         here.or_else(direct).or(open)
      },
   }?;
   Some(Target {
      guild: None,
      channel,
   })
}

/// The jump target in the payload of a person menu's `rows` or `pressed`.
fn menu_target(payload: &Value) -> Option<Target> {
   let context = payload.get("context")?;
   let location = context.get("location").and_then(|location| location.text());
   private_target(unsigned(&context, "user_id")?, location.as_deref())
}

/// Listens on people's menus where the build says which kind of menu it is.
fn listen_people() -> Option<Vec<Listener>> {
   let menus = Surface::Menus.name();
   let targets = Value::parse(&call(menus, MenusOp::Targets.name(), "{}").ok()?)?;
   if !targets
      .items()
      .iter()
      .any(|target| target.text().as_deref() == Some("dm-user"))
   {
      return None;
   }
   let on = |hook: Hook, kind: MenusKind| {
      listen(hook.into(), menus, kind.name(), r#"{"target":"user"}"#).ok()
   };
   Some(vec![
      on(Hook::MenuRows, MenusKind::Rows)?,
      on(Hook::MenuPressed, MenusKind::Pressed)?,
   ])
}

struct JumpTo;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, discord_read, surfaces],
   description: "Adds context menu options to jump to the start or bottom of a channel/DM.",
   version: "1.0.1",
   author: "Samwich, thororen",
   min_sunbird: "2026.12.19.2012",
   tags: Hook,
)]
impl Plugin for JumpTo {
   async fn init() -> Result<(), String> {
      let people = listen_people();
      let mut actions = Vec::new();
      for (channel, user, author, label) in [
         (
            Hook::ChannelFirst,
            Hook::UserFirst,
            Hook::AuthorFirst,
            FIRST,
         ),
         (
            Hook::ChannelLast,
            Hook::UserLast,
            Hook::AuthorLast,
            LAST,
         ),
      ] {
         let row = |conditional| {
            MenuAction {
               row: Choice {
                  label:  label.to_owned(),
                  icon:   None,
                  danger: false,
               },
               priority: 0,
               conditional,
               children: Vec::new(),
            }
         };
         actions.push(
            add_menu_action(channel.into(), MenuTarget::Channel, &row(false))
               .map_err(|err| format!("no menu row on channels: {}", err.name()))?,
         );
         if people.is_none() {
            actions.push(
               add_menu_action(user.into(), MenuTarget::User, &row(true))
                  .map_err(|err| format!("no menu row on people: {}", err.name()))?,
            );
         }
         let message: MessageAction = row(true);
         actions.push(
            add_message_action(author.into(), &message)
               .map_err(|err| format!("no menu row on messages: {}", err.name()))?,
         );
      }
      ACTIONS.set(actions);
      LISTENERS.set(people.unwrap_or_default());

      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = vec![
         subscribe(Hook::Ready.into(), Event::Ready.name(), all)?,
         subscribe(Hook::Created.into(), Event::ChannelCreate.name(), all)?,
         subscribe(Hook::Deleted.into(), Event::ChannelDelete.name(), all)?,
      ];
      for (hook, event) in [
         (Hook::PersonJoined, "CHANNEL_RECIPIENT_ADD"),
         (Hook::PersonLeft, "CHANNEL_RECIPIENT_REMOVE"),
      ] {
         match subscribe(hook.into(), event, all) {
            Ok(found) => hooks.push(found),
            Err(err) => write(Level::Warn, &format!("{event}: {}", err.name())),
         }
      }
      HOOKS.set(hooks);
      learn_private().await;
      Ok(())
   }

   async fn deferred(_tag: Hook, _id: u64) {
      sleep(CACHE_LAG_MS).await;
      learn_private().await;
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      match tag {
         Hook::Ready => defer(Hook::Ready.into(), 0),
         Hook::Created => PRIVATE.with_borrow_mut(|private| private.add(&payload.json())),
         Hook::Deleted => {
            if let Some(id) = unsigned(&payload.json(), "id") {
               PRIVATE.with_borrow_mut(|private| private.remove(id));
            }
         },
         Hook::PersonJoined | Hook::PersonLeft => {
            PRIVATE.with_borrow_mut(|private| {
               private.person(&payload.json(), tag == Hook::PersonJoined);
            });
         },
         _ => {},
      }
   }

   async fn account_switched(_user: u64) {
      PRIVATE.take();
      learn_private().await;
   }

   fn menu_action_visible(_tag: Hook, target: MenuTarget, id: u64) -> bool {
      target != MenuTarget::User || private_target(id, None).is_some()
   }

   async fn menu_action(tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
      match tag {
         Hook::ChannelFirst => channel_target(id).await.jump_to_first(),
         Hook::ChannelLast => channel_target(id).await.jump_to_last().await,
         Hook::UserFirst => {
            if let Some(target) = private_target(id, None) {
               target.jump_to_first();
            }
         },
         Hook::UserLast => {
            if let Some(target) = private_target(id, None) {
               target.jump_to_last().await;
            }
         },
         _ => {},
      }
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag != Hook::MenuRows {
         return None;
      }
      menu_target(&Value::parse(&payload)?)?;
      Some(format!(
         r#"[{{"id":"{ROW_FIRST}","label":"{FIRST}"}},{{"id":"{ROW_LAST}","label":"{LAST}"}}]"#
      ))
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      if tag != Hook::MenuPressed {
         return;
      }
      let Some(pressed) = Value::parse(&payload) else {
         return;
      };
      let (Some(target), Some(id)) = (
         menu_target(&pressed),
         pressed.get("id").and_then(|id| id.text()),
      ) else {
         return;
      };
      match id.as_str() {
         ROW_FIRST => target.jump_to_first(),
         ROW_LAST => target.jump_to_last().await,
         _ => {},
      }
   }

   fn action_visible(_tag: Hook, _message: &Message) -> bool {
      let place = current_place();
      place.channel.is_some() && place.guild.is_some()
   }

   async fn message_action(tag: Hook, _child: Option<u32>, message: &Message) {
      let place = current_place();
      if let (Some(channel), Some(guild)) = (place.channel, place.guild)
         && let Some(author) = message.author().and_then(|author| author.id())
      {
         jump_to_author(guild, channel, author, tag == Hook::AuthorFirst).await;
      }
   }
}
