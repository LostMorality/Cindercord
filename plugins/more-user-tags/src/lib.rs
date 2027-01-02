//! Port of Equicord's MoreUserTags.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/moreUserTags

use std::{
   cell::{
      Cell as Flag,
      RefCell,
   },
   collections::{
      HashMap,
      HashSet,
   },
};

use sunbird::plugin::{
   appearance::{
      Look,
      element_rules,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      defer,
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
      Hold,
      Kind,
      SwitchSpec,
      Value as SettingValue,
      define_page,
      get as get_setting,
   },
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
   ui::{
      Decorator,
      Piece,
      Rendered,
      current_place,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Detail,
   Event,
   ProfileKind,
   ProfileOp,
   Surface,
   Tweak,
};

const ADMINISTRATOR: u64 = 1 << 3;
const KICK_MEMBERS: u64 = 1 << 1;
const BAN_MEMBERS: u64 = 1 << 2;
const MANAGE_CHANNELS: u64 = 1 << 4;
const MANAGE_GUILD: u64 = 1 << 5;
const MANAGE_MESSAGES: u64 = 1 << 13;
const MUTE_MEMBERS: u64 = 1 << 22;
const DEAFEN_MEMBERS: u64 = 1 << 23;
const MOVE_MEMBERS: u64 = 1 << 24;
const MANAGE_ROLES: u64 = 1 << 28;
const MODERATE_MEMBERS: u64 = 1 << 40;

const MIN_SNOWFLAKE: u64 = 1 << 22;
const WATCH_MS: u32 = 700;
/// After the platform icons and before the owner's crown, as Discord orders
/// them.
const TAG_PRIORITY: i32 = 10;
/// Messages remembered at once, and read from the cache in one go.
const SENT_MAX: usize = 4096;
const SENT_READ: usize = 50;

/// Discord's own APP tag wherever it draws one, which ours don't share.
const BOT_TAG: &str = "#app-tag { display: none; }";

/// What makes a tag apply.
#[derive(Clone, Copy)]
enum Rule {
   Webhook,
   Owner,
   Permissions(u64),
}

struct TagDef {
   name:         &'static str,
   display_name: &'static str,
   description:  &'static str,
   rule:         Rule,
}

/// Checked in order, the first match wins, like Equicord's list.
const TAGS: [TagDef; 7] = [
   TagDef {
      name:         "WEBHOOK",
      display_name: "Webhook",
      description:  "Messages sent by webhooks",
      rule:         Rule::Webhook,
   },
   TagDef {
      name:         "OWNER",
      display_name: "Owner",
      description:  "Owns the server",
      rule:         Rule::Owner,
   },
   TagDef {
      name:         "ADMINISTRATOR",
      display_name: "Admin",
      description:  "Has the administrator permission",
      rule:         Rule::Permissions(ADMINISTRATOR),
   },
   TagDef {
      name:         "MODERATOR_STAFF",
      display_name: "Staff",
      description:  "Can manage the server, channels or roles",
      rule:         Rule::Permissions(MANAGE_GUILD | MANAGE_CHANNELS | MANAGE_ROLES),
   },
   TagDef {
      name:         "MODERATOR",
      display_name: "Mod",
      description:  "Can manage messages or kick/ban people",
      rule:         Rule::Permissions(MANAGE_MESSAGES | KICK_MEMBERS | BAN_MEMBERS),
   },
   TagDef {
      name:         "VOICE_MODERATOR",
      display_name: "VC Mod",
      description:  "Can manage voice chats",
      rule:         Rule::Permissions(MOVE_MEMBERS | MUTE_MEMBERS | DEAFEN_MEMBERS),
   },
   TagDef {
      name:         "CHAT_MODERATOR",
      display_name: "Chat Mod",
      description:  "Can timeout people",
      rule:         Rule::Permissions(MODERATE_MEMBERS),
   },
];

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   Author,
   Members,
   Header,
   Load,
   Watch,
   Messages,
   Refresh,
   Profile,
}

#[derive(Clone)]
struct TagSetting {
   text:     String,
   in_chat:  bool,
   in_lists: bool,
}

#[derive(Clone)]
struct Options {
   hide_on_bots:      bool,
   hide_bot_tag:      bool,
   followed_webhooks: bool,
   tags:              Vec<TagSetting>,
}

struct Guild {
   owner: u64,
   roles: HashMap<u64, u64>,
}

struct Overwrite {
   id:    u64,
   allow: u64,
   deny:  u64,
}

/// A message a webhook sent.
#[derive(Clone, Copy, PartialEq, Eq)]
struct WebhookSent {
   author:   u64,
   /// It came from a channel this one follows.
   followed: bool,
}

/// Where a name is drawn: the open server and channel.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Spot {
   guild:   Option<u64>,
   channel: Option<u64>,
}

fn here() -> Spot {
   let place = current_place();
   Spot {
      guild:   place.guild,
      channel: place.channel,
   }
}

#[derive(Default)]
struct State {
   guilds:   HashMap<u64, Option<Guild>>,
   channels: HashMap<u64, Vec<Overwrite>>,
   /// Role ids per `(guild, user)`, `None` when the cache has no member row.
   members:  HashMap<(u64, u64), Option<Vec<u64>>>,
   bots:     HashMap<u64, bool>,
   /// Authors that are webhooks, whose tag goes by the message.
   webhooks: HashSet<u64>,
   /// What was read of each message, `None` for one no webhook sent.
   sent:     HashMap<u64, Option<WebhookSent>>,
   unread:   Vec<(u64, u64)>,
   /// The tag last picked per `(guild, user, in chat)`, shown while what it
   /// depends on is read again, so it doesn't blink.
   picked:   HashMap<(u64, u64, bool), Option<usize>>,
   pending:  Vec<(Spot, u64)>,
   queued:   HashSet<(Spot, u64)>,
   place:    Option<Spot>,
}

struct Held {
   author:   Option<Decorator>,
   headers:  Option<Decorator>,
   members:  Option<Decorator>,
   /// The `profile` surface's nickname-icons hook, where the host has one.
   profile:  Option<Listener>,
   /// Users whose profile asked for a tag, so changes redraw them.
   profiled: HashSet<u64>,
   _hooks:   Vec<Subscription>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static OPTIONS: RefCell<Option<Options>> = const { RefCell::new(None) };
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
   /// Whether the host can leave Discord's own tag out of a message's header.
   static HIDES_TAG: Flag<bool> = const { Flag::new(false) };
   /// Whether it can hide elements, that tag among them.
   static HIDES_ELEMENTS: Flag<bool> = const { Flag::new(false) };
   static NO_BOT_TAG: RefCell<Option<Look>> = const { RefCell::new(None) };
}

fn key(tag: &TagDef, field: &str) -> String {
   format!("tagSettings.{}.{field}", tag.name)
}

fn switch_field(key: String, title: &str, description: Option<&str>, default: bool) -> Field {
   Field {
      key,
      title: title.to_owned(),
      description: description.map(str::to_owned),
      kind: FieldKind::Basic(Kind::Switch(SwitchSpec {
         default,
         holds: None,
      })),
   }
}

/// The settings page: the original's switches, then a card per tag. `options`
/// has the texts the examples show, else they show the defaults.
fn fields(options: Option<&Options>) -> Vec<Field> {
   let mut fields = vec![
      switch_field(
         "dontShowForBots".to_owned(),
         "Dont Show For Bots",
         Some("Don't show extra tags for bots (excluding webhooks)"),
         false,
      ),
      switch_field(
         "showWebhookTagFully".to_owned(),
         "Show Webhook Tag Fully",
         Some("Show Webhook tag in followed channels like announcements"),
         false,
      ),
      Field {
         key:         "noAppsAllowed".to_owned(),
         title:       "No Apps Allowed".to_owned(),
         description: Some("Replaces app for bot".to_owned()),
         kind:        FieldKind::Basic(Kind::Switch(SwitchSpec {
            default: false,
            holds:   Some(Hold::Tweak(Tweak::MoreUserTags.name().to_owned())),
         })),
      },
   ];
   if HIDES_TAG.get() || HIDES_ELEMENTS.get() {
      fields.insert(
         1,
         switch_field(
            "dontShowBotTag".to_owned(),
            "Dont Show Bot Tag",
            Some("Only show extra tags for bots / Hide [APP] text"),
            false,
         ),
      );
   }
   for (index, tag) in TAGS.iter().enumerate() {
      let text = options.map_or(tag.display_name, |options| &options.tags[index].text);
      fields.extend([
         Field {
            key:         format!("card:{}", tag.name),
            title:       format!("{} Tag", tag.display_name),
            description: Some(tag.description.to_owned()),
            kind:        FieldKind::Notice(false),
         },
         Field {
            key:         format!("example:{}", tag.name),
            title:       format!("Example: {}", text.to_uppercase()),
            description: None,
            kind:        FieldKind::Notice(false),
         },
         Field {
            key:         key(tag, "text"),
            title:       format!("Text on tag (default: {})", tag.display_name),
            description: None,
            kind:        FieldKind::Basic(Kind::Text(tag.display_name.to_owned())),
         },
         switch_field(key(tag, "showInChat"), "Show in messages", None, true),
         switch_field(
            key(tag, "showInNotChat"),
            "Show in member list and profiles",
            None,
            true,
         ),
      ]);
   }
   fields
}

fn switch(key: &str, default: bool) -> bool {
   match get_setting(key) {
      SettingValue::Switch(on) => on,
      _ => default,
   }
}

fn load_options() -> Options {
   let tags = TAGS
      .iter()
      .map(|tag| {
         let text = match get_setting(&key(tag, "text")) {
            SettingValue::Text(text) if !text.trim().is_empty() => text.trim().to_owned(),
            _ => tag.display_name.to_owned(),
         };
         TagSetting {
            text,
            in_chat: switch(&key(tag, "showInChat"), true),
            in_lists: switch(&key(tag, "showInNotChat"), true),
         }
      })
      .collect();
   Options {
      hide_on_bots: switch("dontShowForBots", false),
      hide_bot_tag: switch("dontShowBotTag", false),
      followed_webhooks: switch("showWebhookTagFully", false),
      tags,
   }
}

fn options() -> Options {
   OPTIONS.with_borrow_mut(|options| options.get_or_insert_with(load_options).clone())
}

fn invalidate(user: Option<u64>) {
   let profile = HELD.with_borrow(|held| {
      let held = held.as_ref()?;
      for decorator in [&held.author, &held.members].into_iter().flatten() {
         decorator.invalidate(user);
      }
      if let Some(headers) = &held.headers {
         match user {
            None => headers.invalidate(None),
            Some(user) => {
               let sent = STATE.with_borrow(|state| {
                  state
                     .sent
                     .iter()
                     .filter(|(_, sent)| sent.is_some_and(|sent| sent.author == user))
                     .map(|(message, _)| *message)
                     .collect::<Vec<_>>()
               });
               for message in sent {
                  headers.invalidate(Some(message));
               }
            },
         }
      }
      let shown = user.is_none_or(|user| held.profiled.contains(&user));
      (held.profile.is_some() && shown).then_some(())
   });
   if profile.is_some() {
      let args = user.map_or_else(|| "null".to_owned(), |user| format!("{{\"user\":\"{user}\"}}"));
      let _ = call(Surface::Profile.name(), ProfileOp::Refresh.name(), &args);
   }
}

/// One nickname icon of the `profile` surface.
#[derive(sunbird_sdk::ToJson)]
struct NicknameIcon {
   icon:    String,
   tooltip: String,
   tag:     bool,
}

/// The `nickname-icons` answer for the profile in `payload`: the user's tag
/// in the open server, as the lists show it. The icon is left empty, so the
/// host draws the tooltip, the tag's text, as a tag in its place.
fn nickname_icons(payload: &str) -> Option<String> {
   let user = Value::parse(payload)?.get("user")?.text()?.parse::<u64>().ok()?;
   HELD.with_borrow_mut(|held| {
      if let Some(held) = held {
         if held.profiled.len() > 256 {
            held.profiled.clear();
         }
         held.profiled.insert(user);
      }
   });
   let rendered = render_for(user, false, None)?;
   let text = rendered
      .pieces
      .into_iter()
      .map(|piece| piece.text)
      .collect::<String>();
   (!text.is_empty()).then(|| {
      vec![NicknameIcon {
         icon:    String::new(),
         tooltip: text,
         tag:     true,
      }]
      .to_json()
   })
}

fn bits(value: Option<Value>) -> u64 {
   value.and_then(|value| value.unsigned()).unwrap_or(0)
}

/// Discord's permission resolution: owner, then base roles, then channel
/// overwrites.
fn permissions(
   guild_id: u64,
   guild: &Guild,
   user: u64,
   roles: &[u64],
   overwrites: &[Overwrite],
) -> u64 {
   if user == guild.owner {
      return u64::MAX;
   }
   let mut base = guild.roles.get(&guild_id).copied().unwrap_or(0);
   for role in roles {
      base |= guild.roles.get(role).copied().unwrap_or(0);
   }
   if base & ADMINISTRATOR != 0 {
      return u64::MAX;
   }
   if let Some(everyone) = overwrites.iter().find(|overwrite| overwrite.id == guild_id) {
      base &= !everyone.deny;
      base |= everyone.allow;
   }
   let (mut allow, mut deny) = (0, 0);
   for overwrite in overwrites
      .iter()
      .filter(|overwrite| roles.contains(&overwrite.id))
   {
      allow |= overwrite.allow;
      deny |= overwrite.deny;
   }
   base &= !deny;
   base |= allow;
   if let Some(member) = overwrites.iter().find(|overwrite| overwrite.id == user) {
      base &= !member.deny;
      base |= member.allow;
   }
   base
}

enum Lookup {
   Known(Option<usize>),
   Missing,
}

/// The index into `TAGS` that `user` gets at `place`, or their message `sent`.
fn pick(
   place: Spot,
   user: u64,
   in_chat: bool,
   sent: Option<WebhookSent>,
   options: &Options,
) -> Lookup {
   let Some(guild_id) = place.guild else {
      return Lookup::Known(None);
   };
   STATE.with_borrow(|state| {
      let Some(guild) = state.guilds.get(&guild_id) else {
         return Lookup::Missing;
      };
      let Some(member) = state.members.get(&(guild_id, user)) else {
         return Lookup::Missing;
      };
      let Some(guild) = guild else {
         return Lookup::Known(None);
      };
      if let Some(channel) = place.channel
         && !state.channels.contains_key(&channel)
      {
         return Lookup::Missing;
      }
      if state.bots.get(&user).copied().unwrap_or(false) && options.hide_on_bots {
         return Lookup::Known(None);
      }
      let overwrites = place
         .channel
         .and_then(|channel| state.channels.get(&channel))
         .map_or(&[][..], Vec::as_slice);
      let roles = member.as_deref().unwrap_or(&[]);
      let perms = permissions(guild_id, guild, user, roles, overwrites);
      let owner = guild.owner == user;
      for (index, (tag, setting)) in TAGS.iter().zip(&options.tags).enumerate() {
         if in_chat && !setting.in_chat || !in_chat && !setting.in_lists {
            continue;
         }
         // With the Owner tag off, the owner would match every permission tag.
         let owner_setting = &options.tags[1];
         if owner && (in_chat && !owner_setting.in_chat || !in_chat && !owner_setting.in_lists) {
            continue;
         }
         let hit = match tag.rule {
            // Only a message tells a webhook from a bot, so lists and profiles never show it.
            Rule::Webhook => {
               sent.is_some_and(|sent| !sent.followed || options.followed_webhooks)
            },
            Rule::Owner => owner,
            Rule::Permissions(mask) => perms & mask != 0,
         };
         if hit {
            return Lookup::Known(Some(index));
         }
      }
      Lookup::Known(None)
   })
}

/// The tag of message `id`, where a webhook sent it.
fn render_sent(id: u64) -> Option<Rendered> {
   let known = STATE.with_borrow(|state| state.sent.get(&id).copied());
   if known.is_none() {
      // A chat beside the open one draws its messages too.
      let channel = drawn_message(id)
         .and_then(|message| message.channel())
         .or_else(|| here().channel)?;
      STATE.with_borrow_mut(|state| {
         if state.sent.len() >= SENT_MAX {
            state.sent.clear();
         }
         // Holds its place, so it is read once.
         state.sent.insert(id, None);
         state.unread.push((channel, id));
         if state.unread.len() == 1 {
            defer(Hook::Header.into(), id);
         }
      });
   }
   let sent = known.flatten()?;
   render_for(sent.author, true, Some(sent))
}

fn render_for(user: u64, in_chat: bool, sent: Option<WebhookSent>) -> Option<Rendered> {
   if user < MIN_SNOWFLAKE {
      return None;
   }
   let place = here();
   let guild = place.guild?;
   let options = options();
   let index = match pick(place, user, in_chat, sent, &options) {
      Lookup::Known(index) => {
         if sent.is_none() {
            STATE.with_borrow_mut(|state| state.picked.insert((guild, user, in_chat), index));
         }
         index
      },
      Lookup::Missing => {
         let queued = STATE.with_borrow_mut(|state| {
            let fresh = state.queued.insert((place, user));
            if fresh {
               state.pending.push((place, user));
            }
            fresh
         });
         if queued {
            defer(Hook::Load.into(), user);
         }
         STATE.with_borrow(|state| state.picked.get(&(guild, user, in_chat)).copied().flatten())
      },
   };
   let setting = &options.tags[index?];
   Some(Rendered {
      pieces: vec![Piece {
         text:  setting.text.to_uppercase(),
         color: None,
         icons: Vec::new(),
      }],
      tint:   None,
   })
}

/// Hides Discord's own tag in lists, profiles and messages while `on`.
fn sync_bot_tag(on: bool) {
   NO_BOT_TAG.with_borrow_mut(|look| {
      if on != look.is_some() {
         *look = on.then(|| element_rules(BOT_TAG).ok()).flatten();
      }
   });
}

/// Leaves Discord's own tag out of the name being drawn. False where it stays.
fn hide_bot_tag() -> bool {
   let detail = Detail {
      hide_tag: true,
      ..Detail::default()
   };
   HIDES_TAG.get()
      && options().hide_bot_tag
      && call(
         Surface::Decorations.name(),
         DecorationsOp::Detail.name(),
         &detail.json(),
      )
      .is_ok()
}

fn text_cell(cell: Option<&Cell>) -> Option<String> {
   match cell? {
      Cell::Text(text) => Some(text.clone()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      Cell::Integer(value) => Some(value.to_string()),
      _ => None,
   }
}

async fn row_json(table: &str, key: String) -> Result<Option<Value>, String> {
   let rows = sql(
      format!("SELECT CAST(v AS TEXT) FROM {table} WHERE k = ? LIMIT 1"),
      vec![key],
   )
   .await?;
   Ok(rows
      .rows
      .first()
      .and_then(|row| text_cell(row.first()))
      .and_then(|text| Value::parse(&text)))
}

/// A server as cached. Newer builds keep its roles in a table of their own, so
/// they are put back into it here.
async fn guild_row(guild: u64) -> Result<Option<Value>, String> {
   let key = format!("{guild:020}");
   let found = row_json("guilds", key.clone()).await?;
   let whole = found.as_ref().is_none_or(|guild| {
      guild
         .get("roles")
         .is_some_and(|roles| !roles.items().is_empty() || !roles.entries().is_empty())
   });
   if whole {
      return Ok(found);
   }
   let joined = sql(
      "SELECT json_set(CAST(v AS TEXT), '$.roles', json((SELECT \
       json_group_array(json(json_set(CAST(r.v AS TEXT), '$.id', CAST(CAST(substr(r.k, 22) AS \
       INTEGER) AS TEXT)))) FROM roles r WHERE r.k > ? AND r.k < ?))) AS v FROM guilds WHERE k = \
       ? LIMIT 1"
         .to_owned(),
      vec![format!("{key}:"), format!("{key};"), key],
   )
   .await;
   match joined {
      Ok(rows) => {
         let text = text_cell(rows.rows.first().and_then(|row| row.first()));
         Ok(text.and_then(|text| Value::parse(&text)).or(found))
      },
      // A build without that table keeps the roles on the row.
      Err(err) if err.contains("no such table") => Ok(found),
      Err(err) => Err(err),
   }
}

/// The overwrites newer builds keep in a table of their own.
async fn stored_overwrites(guild: u64, channel: u64) -> Result<Option<Value>, String> {
   let row = match row_json("channel_overwrites", format!("{guild:020}:{channel:020}")).await {
      Err(err) if err.contains("no such table") => None,
      row => row?,
   };
   Ok(row.map(|row| row.get("permission_overwrites").unwrap_or(row)))
}

fn parse_guild(json: &Value) -> Option<Guild> {
   let owner = json.get("properties")?.get("owner_id")?.unsigned()?;
   let roles = json
      .get("roles")
      .map(|roles| roles.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|role| Some((role.get("id")?.unsigned()?, bits(role.get("permissions")))))
      .collect();
   Some(Guild { owner, roles })
}

fn parse_overwrites(json: &Value) -> Option<Vec<Overwrite>> {
   let list = json.get("permission_overwrites")?;
   Some(overwrite_list(&list))
}

fn overwrite_list(list: &Value) -> Vec<Overwrite> {
      list
         .items()
         .iter()
         .filter_map(|overwrite| {
            Some(Overwrite {
               id:    overwrite.get("id")?.unsigned()?,
               allow: bits(overwrite.get("allow")),
               deny:  bits(overwrite.get("deny")),
            })
         })
         .collect()
}

fn role_ids(member: &Value) -> Vec<u64> {
   member
      .get("roles")
      .map(|roles| roles.items())
      .unwrap_or_default()
      .iter()
      .filter_map(Value::unsigned)
      .collect()
}

async fn load_guild(guild: u64) -> Result<(), String> {
   let parsed = guild_row(guild)
      .await?
      .as_ref()
      .and_then(parse_guild);
   STATE.with_borrow_mut(|state| state.guilds.insert(guild, parsed));
   Ok(())
}

/// A thread keeps no overwrites of its own, so its parent's apply.
async fn load_channel(guild: u64, channel: u64) -> Result<(), String> {
   let mut id = channel;
   let mut overwrites = Vec::new();
   for _ in 0..2 {
      let Some(json) = row_json("channels", format!("{guild:020}:{id:020}")).await? else {
         break;
      };
      if let Some(found) = parse_overwrites(&json) {
         overwrites = found;
         break;
      }
      if let Some(found) = stored_overwrites(guild, id).await? {
         overwrites = overwrite_list(&found);
         break;
      }
      match json.get("parent_id").and_then(|parent| parent.unsigned()) {
         Some(parent) => id = parent,
         None => break,
      }
   }
   STATE.with_borrow_mut(|state| state.channels.insert(channel, overwrites));
   Ok(())
}

async fn load_member(guild: u64, user: u64) -> Result<(), String> {
   let roles = row_json("members", format!("{guild:020}:{user:020}"))
      .await?
      .map(|member| role_ids(&member));
   let bot = row_json("users", format!("{user:020}"))
      .await?
      .and_then(|user| user.get("bot"))
      .and_then(|bot| bot.boolean());
   STATE.with_borrow_mut(|state| {
      state.members.insert((guild, user), roles);
      if let Some(bot) = bot {
         state.bots.insert(user, bot);
      }
   });
   Ok(())
}

fn is_followed(message: &Value) -> bool {
   message.get("type").and_then(|kind| kind.unsigned()) == Some(0)
      && message
         .get("message_reference")
         .is_some_and(|reference| !matches!(reference.kind(), sunbird::plugin::json::Kind::Null))
}

/// Webhook authors carry the `0000` discriminator; bot replies to interactions
/// also carry a `webhook_id` and are no webhooks.
fn webhook_message(message: &Value) -> Option<bool> {
   message.get("webhook_id")?.unsigned()?;
   let author = message.get("author")?;
   let discriminator = author.get("discriminator").and_then(|value| value.text());
   (discriminator.as_deref() == Some("0000")).then(|| is_followed(message))
}

/// The id of `message`, and who sent it as a webhook if one did.
fn sent_by(message: &Value) -> Option<(u64, Option<WebhookSent>)> {
   let id = message.get("id")?.unsigned()?;
   let sent = webhook_message(message).and_then(|followed| {
      Some(WebhookSent {
         author: message.get("author")?.get("id")?.unsigned()?,
         followed,
      })
   });
   Some((id, sent))
}

/// Notes it, and tells whether its author was not known as a webhook.
fn note_sent(state: &mut State, id: u64, sent: Option<WebhookSent>) -> bool {
   state.sent.insert(id, sent);
   sent.is_some_and(|sent| state.webhooks.insert(sent.author))
}

/// Reads the messages drawn since the last time, which webhooks may have sent.
async fn read_sent() {
   let unread = STATE.with_borrow_mut(|state| std::mem::take(&mut state.unread));
   for some in unread.chunks(SENT_READ) {
      let slots = vec!["?"; some.len()].join(",");
      let keys = some
         .iter()
         .map(|(channel, id)| format!("{channel:020}:{id:020}"))
         .collect();
      let rows = sql(
         format!(
            "SELECT CAST(v AS TEXT) FROM messages WHERE k IN ({slots}) AND json_extract(CAST(v AS \
             TEXT), '$.webhook_id') IS NOT NULL"
         ),
         keys,
      )
      .await;
      let rows = match rows {
         Ok(rows) => rows.rows,
         Err(err) => {
            write(Level::Warn, &format!("reading messages: {err}"));
            continue;
         },
      };
      for (id, sent) in rows
         .iter()
         .filter_map(|row| text_cell(row.first()))
         .filter_map(|text| sent_by(&Value::parse(&text)?))
      {
         let Some(sent) = sent else {
            continue;
         };
         if STATE.with_borrow_mut(|state| note_sent(state, id, Some(sent))) {
            invalidate(Some(sent.author));
         } else {
            HELD.with_borrow(|held| {
               if let Some(headers) = held.as_ref().and_then(|held| held.headers.as_ref()) {
                  headers.invalidate(Some(id));
               }
            });
         }
      }
   }
}

async fn load(place: Spot, user: u64) -> Result<(), String> {
   let Some(guild) = place.guild else {
      return Ok(());
   };
   let (has_guild, has_member, has_channel) = STATE.with_borrow(|state| {
      (
         state.guilds.contains_key(&guild),
         state.members.contains_key(&(guild, user)),
         place
            .channel
            .is_none_or(|channel| state.channels.contains_key(&channel)),
      )
   });
   if !has_guild {
      load_guild(guild).await?;
   }
   if !has_member {
      load_member(guild, user).await?;
   }
   if let Some(channel) = place.channel
      && !has_channel
   {
      load_channel(guild, channel).await?;
   }
   Ok(())
}

async fn drain() {
   let batch = STATE.with_borrow_mut(|state| std::mem::take(&mut state.pending));
   for (place, user) in batch {
      if let Err(err) = load(place, user).await {
         write(Level::Warn, &format!("cache read for {user}: {err}"));
         // Marks the gaps as known so render stops asking for them.
         STATE.with_borrow_mut(|state| {
            if let Some(guild) = place.guild {
               state.guilds.entry(guild).or_insert(None);
               state.members.entry((guild, user)).or_insert(None);
            }
            if let Some(channel) = place.channel {
               state.channels.entry(channel).or_default();
            }
         });
      }
      STATE.with_borrow_mut(|state| state.queued.remove(&(place, user)));
      invalidate(Some(user));
   }
}

/// Decorations are kept per user, so a tag drawn in one server would show in
/// the next.
async fn watch() {
   loop {
      let place = here();
      let moved = STATE.with_borrow_mut(|state| {
         let moved = state.place.is_some_and(|last| last != place);
         state.place = Some(place);
         moved
      });
      if moved {
         invalidate(None);
      }
      sleep(WATCH_MS).await;
   }
}

fn on_message(payload: &Payload) {
   let json = payload.json();
   let Some(author) = json
      .get("author")
      .and_then(|author| author.get("id"))
      .and_then(|id| id.unsigned())
   else {
      return;
   };
   let bot = json
      .get("author")
      .and_then(|author| author.get("bot"))
      .and_then(|bot| bot.boolean());
   let sent = sent_by(&json);
   let guild = payload.guild();
   let roles = json.get("member").map(|member| role_ids(&member));
   let changed = STATE.with_borrow_mut(|state| {
      let mut changed = false;
      if let Some(bot) = bot {
         changed |= state.bots.insert(author, bot) != Some(bot);
      }
      if let Some((id, sent)) = sent {
         if state.sent.len() >= SENT_MAX {
            state.sent.clear();
         }
         changed |= note_sent(state, id, sent);
      }
      if let (Some(guild), Some(roles)) = (guild, roles) {
         let roles = Some(roles);
         if state.members.get(&(guild, author)) != Some(&roles) {
            state.members.insert((guild, author), roles);
            changed = true;
         }
      }
      changed
   });
   if changed {
      invalidate(Some(author));
   }
}

/// Server, role and member changes drop what was read for that server.
fn on_change(payload: &Payload) {
   let json = payload.json();
   let guild = payload
      .guild()
      .or_else(|| json.get("guild_id").and_then(|id| id.unsigned()))
      .or_else(|| {
         (payload.event() == "GUILD_UPDATE")
            .then(|| json.get("id")?.unsigned())
            .flatten()
      });
   let Some(guild) = guild else {
      return;
   };
   let user = json
      .get("user")
      .and_then(|user| user.get("id"))
      .and_then(|id| id.unsigned());
   STATE.with_borrow_mut(|state| {
      match (payload.event().as_str(), user) {
         ("GUILD_MEMBER_UPDATE", Some(user)) => {
            state.members.insert((guild, user), Some(role_ids(&json)));
         },
         ("CHANNEL_UPDATE", _) => {
            if let Some(channel) = json.get("id").and_then(|id| id.unsigned()) {
               state.channels.remove(&channel);
            }
         },
         _ => {
            state.guilds.remove(&guild);
         },
      }
   });
   invalidate(user);
}

struct MoreUserTags;

#[sunbird_sdk::plugin(
   tags: Hook,
   grants: [gateway, surfaces],
   description: "Adds tags for webhooks and moderative roles (owner, admin, etc.)",
   version: "1.1.0",
   min_sunbird: "2027.01.02.0130",
   author: "Cynosphere, sunnie, RyanCaoDev, LordElias, AutumnVN, Hen, meowabyte",
)]
impl Plugin for MoreUserTags {
   async fn init() -> Result<(), String> {
      let parts = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      )
      .map(DecorationParts::new)
      .unwrap_or_default();
      HIDES_TAG.set(parts.has(DecorationPart::HideTag));
      HIDES_ELEMENTS.set(element_rules(BOT_TAG).is_ok());
      // Saved values can only be read once their settings are on the page.
      define_page(&fields(None));
      let options = load_options();
      define_page(&fields(Some(&options)));
      sync_bot_tag(options.hide_bot_tag);
      OPTIONS.set(Some(options));
      let author = decorate(Hook::Author.into(), Decoration::AuthorName.name(), TAG_PRIORITY);
      let members = decorate(Hook::Members.into(), Decoration::MemberName.name(), TAG_PRIORITY);
      if author.is_err() && members.is_err() {
         return Err("no name decorations in this build".to_owned());
      }
      let headers = decorate(Hook::Header.into(), Decoration::MessageHeader.name(), TAG_PRIORITY);
      for decorator in [&author, &members, &headers].into_iter().flatten() {
         let _ = decorator.set_tag(true);
      }
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = Vec::new();
      match subscribe(Hook::Messages.into(), Event::MessageCreate.name(), all) {
         Ok(hook) => hooks.push(hook),
         Err(err) => write(Level::Warn, &format!("MESSAGE_CREATE: {}", err.name())),
      }
      for event in [
         "GUILD_UPDATE",
         "GUILD_ROLE_CREATE",
         "GUILD_ROLE_UPDATE",
         "GUILD_ROLE_DELETE",
         "GUILD_MEMBER_UPDATE",
         Event::ChannelUpdate.name(),
      ] {
         if let Ok(hook) = subscribe(Hook::Refresh.into(), event, all) {
            hooks.push(hook);
         }
      }
      // Next to the name on profiles too, like the original's profile tag.
      let profile = listen(
         Hook::Profile.into(),
         Surface::Profile.name(),
         ProfileKind::NicknameIcons.name(),
         "null",
      )
      .ok();
      HELD.set(Some(Held {
         author: author.ok(),
         headers: headers.ok(),
         members: members.ok(),
         profile,
         profiled: HashSet::new(),
         _hooks: hooks,
      }));
      defer(Hook::Watch.into(), 0);
      Ok(())
   }

   async fn deferred(tag: Hook, _id: u64) {
      match tag {
         Hook::Load => drain().await,
         Hook::Header => read_sent().await,
         Hook::Watch => watch().await,
         _ => {},
      }
   }

   async fn setting_changed(key: String, _value: SettingValue) {
      let options = load_options();
      if key.ends_with(".text") {
         define_page(&fields(Some(&options)));
      }
      sync_bot_tag(options.hide_bot_tag);
      OPTIONS.set(Some(options));
      invalidate(None);
   }

   fn surface_filter(tag: Hook, _area: String, kind: String, payload: String) -> Option<String> {
      (matches!(tag, Hook::Profile) && kind == ProfileKind::NicknameIcons.name())
         .then(|| nickname_icons(&payload))?
   }

   fn render(tag: Hook, id: u64) -> Option<Rendered> {
      match tag {
         Hook::Author => {
            let hidden = hide_bot_tag();
            let webhook = STATE.with_borrow(|state| state.webhooks.contains(&id));
            let tag = (!webhook).then(|| render_for(id, true, None)).flatten();
            tag.or_else(|| {
               hidden.then(|| {
                  Rendered {
                     pieces: Vec::new(),
                     tint:   None,
                  }
               })
            })
         },
         Hook::Members => render_for(id, false, None),
         Hook::Header => render_sent(id),
         _ => None,
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      match tag {
         Hook::Messages => on_message(payload),
         Hook::Refresh => on_change(payload),
         _ => {},
      }
   }
}
