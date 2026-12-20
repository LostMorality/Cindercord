//! The Role Details window: a list of roles and members on the left, the
//! picked one's permissions ticked or crossed on the right.

use std::collections::HashSet;

use sunbird_sdk::ProfileOp;

use super::{
   EVERYONE,
   Role,
   Surface,
   THREADS,
   Value,
   big,
   big_optional,
   cached_user,
   call,
   guild_name,
   guild_roles,
   name_of,
   overwrite_kind,
   pad,
   parse_cell_text,
   quote,
   row_value,
   sql,
   unpad,
};

/// Every permission in the original's order, with Discord's own words for it.
pub const ROWS: [(u32, &str); 52] = [
   (0, "Allows members to invite new people to this server."),
   (
      1,
      "Kick will remove other members from this server. Kicked members will be able to rejoin if \
       they have another invite. If the server enables Member Requirements, this permission \
       enables the ability to approve or reject members who request to join.",
   ),
   (
      2,
      "Allows members to permanently ban and delete the message history of other members from \
       this server.",
   ),
   (
      3,
      "Members with this permission will have every permission and will also bypass all channel \
       specific permissions or restrictions (for example, these members would get access to all \
       private channels). This is a dangerous permission to grant.",
   ),
   (4, "Allows members to create, edit, or delete channels."),
   (
      5,
      "Allow members to change this server's name, switch regions, view all invites, add apps to \
       this server and create and update AutoMod rules.",
   ),
   (
      26,
      "Allows members to change their own nickname, a custom name for just this server.",
   ),
   (
      27,
      "Allows members to change the nicknames of other members.",
   ),
   (
      28,
      "Allows members to create new roles and edit or delete roles lower than their highest role. \
       Also allows members to change permissions of individual channels that they have access to.",
   ),
   (
      29,
      "Allows members to create, edit, or delete webhooks, which can post messages from other \
       apps or sites into this server.",
   ),
   (
      30,
      "Allows members to edit or remove custom emoji, stickers, and sounds in this server.",
   ),
   (
      43,
      "Allows members to add custom emoji, stickers, and sounds in this server.",
   ),
   (
      7,
      "Allows members to view a record of who made which changes in this server.",
   ),
   (
      10,
      "Allows members to view channels by default (excluding private channels).",
   ),
   (
      19,
      "Allows members to view Server Insights, which shows data on community growth, engagement, \
       and more. This will allow them to see certain data about channel activity, even for \
       channels they cannot access.",
   ),
   (
      41,
      "Allows members to view Server Subscription Insights, which shows data on revenue, \
       subscribers, and free trials.",
   ),
   (
      40,
      "When you put a user in timeout they will not be able to send messages in chat, reply \
       within threads, react to messages, or speak in voice or Stage channels.",
   ),
   (39, "Allows members to use Activities."),
   (
      50,
      "Allows apps that members have added to their account to post messages. When disabled, the \
       messages will be private.",
   ),
   (
      11,
      "Allow members to send messages in text channels and create posts in forum channels.",
   ),
   (
      12,
      "Allows members to send text-to-speech messages by starting a message with /tts. These \
       messages can be heard by anyone focused on the channel.",
   ),
   (
      13,
      "Allows members to delete or remove embeds from messages by other members.",
   ),
   (
      14,
      "Allows links that members share to show embedded content in text channels.",
   ),
   (
      15,
      "Allows members to upload files or media in text channels.",
   ),
   (
      16,
      "Allows members to read previous messages sent in channels. If this permission is disabled, \
       members only see messages sent when they are online. This does not fully apply to threads \
       and forum posts.",
   ),
   (
      17,
      "Allows members to use @everyone (everyone in the server) or @here (only online members in \
       that channel). They can also @mention all roles, even if the role\u{2019}s \u{201c}Allow \
       anyone to mention this role\u{201d} permission is disabled.",
   ),
   (
      18,
      "Allows members to use emoji from other servers, if they\u{2019}re a Discord Nitro member.",
   ),
   (
      6,
      "Allows members to add new emoji reactions to a message. If this permission is disabled, \
       members can still react using any existing reactions on a message.",
   ),
   (
      31,
      "Allows members to use commands from applications, including slash commands and context \
       menu commands.",
   ),
   (
      34,
      "Allows members to rename, delete, close, and turn on slow mode for threads and posts. They \
       can also view private threads.",
   ),
   (
      35,
      "Allow members to create threads that everyone in a channel can view.",
   ),
   (36, "Allow members to create invite-only threads."),
   (
      37,
      "Allows members to use stickers from other servers, if they\u{2019}re a Discord Nitro \
       member.",
   ),
   (
      38,
      "Allow members to send messages in threads and in posts on forum channels.",
   ),
   (46, "Allows members to send voice messages."),
   (49, "Allows members to create polls."),
   (51, "Allows members to pin or unpin any message."),
   (
      52,
      "Allows members to send messages without being affected by slowmode.",
   ),
   (20, "Allows members to join voice channels and hear others."),
   (
      21,
      "Allows members to talk in voice channels. If this permission is disabled, members are \
       default muted until somebody with the \u{201c}Mute Members\u{201d} permission un-mutes \
       them.",
   ),
   (
      22,
      "Allows members to mute other members in voice channels for everyone.",
   ),
   (
      23,
      "Allows members to deafen other members in voice channels, which means they won\u{2019}t be \
       able to speak or hear others.",
   ),
   (
      24,
      "Allows members to disconnect or move other members between voice channels that the member \
       with this permission has access to.",
   ),
   (
      25,
      "Allows members to speak in voice channels by simply talking. If this permission is \
       disabled, members are required to use Push-to-talk. Good for controlling background noise \
       or noisy members.",
   ),
   (
      8,
      "Allows members to be more easily heard in voice channels. When activated, the volume of \
       others without this permission will be automatically lowered.",
   ),
   (
      9,
      "Allows members to share their video, screen share, or stream a game in this server.",
   ),
   (42, "Allows members to send sounds from server soundboard."),
   (
      45,
      "Allows members to use sounds from other servers, if they're a Discord Nitro member.",
   ),
   (
      48,
      "Allows members to create and edit voice channel status.",
   ),
   (
      32,
      "Allow requests to speak in Stage channels. Stage moderators manually approve or deny each \
       request.",
   ),
   (33, "Allows members to edit and cancel events."),
   (44, "Allows members to create events."),
];

/// Who has a list of permissions.
enum Holder {
   Role(Role),
   User {
      id:     u64,
      name:   String,
      avatar: String,
   },
   Owner,
}

struct Entry {
   holder: Holder,
   allow:  u64,
   deny:   u64,
}

impl Entry {
   /// A role's server permissions: what it doesn't allow, it denies.
   fn role(role: Role) -> Self {
      Self {
         allow:  role.permissions,
         deny:   !role.permissions,
         holder: Holder::Role(role),
      }
   }

   fn json(&self) -> String {
      let places = |bits: u64| {
         ROWS
            .iter()
            .enumerate()
            .filter(|(_, (bit, _))| bits & (1 << bit) != 0)
            .map(|(place, _)| place.to_string())
            .collect::<Vec<_>>()
            .join(",")
      };
      let who = match &self.holder {
         Holder::Role(role) => {
            let color = match role.color {
               0 => "null".to_owned(),
               color => color.to_string(),
            };
            let image = role.icon.as_ref().map_or_else(
               || "null".to_owned(),
               |icon| {
                  quote(&format!(
                     "https://cdn.discordapp.com/role-icons/{}/{icon}.webp?size=40",
                     role.id
                  ))
               },
            );
            format!(
               "\"kind\":\"role\",\"id\":\"{}\",\"label\":{},\"color\":{color},\"image\":{image}",
               role.id,
               quote(&role.name)
            )
         },
         Holder::User { id, name, avatar } => {
            format!(
               "\"kind\":\"user\",\"id\":\"{id}\",\"label\":{},\"image\":{}",
               quote(name),
               quote(avatar)
            )
         },
         Holder::Owner => "\"kind\":\"owner\",\"label\":\"@owner\"".to_owned(),
      };
      format!(
         "{{{who},\"on\":[{}],\"off\":[{}]}}",
         places(self.allow),
         places(self.deny)
      )
   }
}

/// Highest role first, `@everyone` by its name.
fn sorted_roles(guild_id: u64, guild: &Value) -> Vec<Role> {
   let mut roles = guild_roles(guild);
   for role in &mut roles {
      if role.id == guild_id {
         EVERYONE.clone_into(&mut role.name);
      }
   }
   roles.sort_by_key(|role| (std::cmp::Reverse(role.position), role.id));
   roles
}

fn show(header: &str, entries: &[Entry]) -> Result<(), String> {
   let lines = ROWS
      .iter()
      .map(|(bit, tip)| {
         format!(
            "{{\"label\":{},\"tip\":{}}}",
            quote(name_of(*bit).unwrap_or_default()),
            quote(tip)
         )
      })
      .collect::<Vec<_>>()
      .join(",");
   let items = entries
      .iter()
      .map(Entry::json)
      .collect::<Vec<_>>()
      .join(",");
   let args = format!(
      "{{\"title\":{},\"empty\":\"No permissions to \
       display!\",\"lines\":[{lines}],\"items\":[{items}]}}",
      quote(&format!("{header} Permissions"))
   );
   call(Surface::Profile.name(), ProfileOp::Details.name(), &args)
      .map(|_| ())
      .map_err(|err| err.name().to_owned())
}

/// A member's roles, and that they own the server.
pub async fn member(guild_id: u64, user: u64) -> Result<(), String> {
   let guild = row_value("guilds", &pad(guild_id))
      .await?
      .ok_or("This server is not in Phoenix's cache.")?;
   let member = row_value("members", &format!("{}:{}", pad(guild_id), pad(user)))
      .await?
      .ok_or("This member is not in Phoenix's cache yet.")?;
   let held: HashSet<u64> = member
      .get("roles")
      .filter(|roles| roles.kind() == super::sunbird::plugin::json::Kind::Array)
      .map(|roles| roles.items().iter().map(big).collect())
      .unwrap_or_default();
   let mut entries: Vec<Entry> = sorted_roles(guild_id, &guild)
      .into_iter()
      .filter(|role| role.id == guild_id || held.contains(&role.id))
      .map(Entry::role)
      .collect();
   if super::owner_of(&guild) == Some(user) {
      entries.push(Entry {
         holder: Holder::Owner,
         allow:  u64::MAX,
         deny:   0,
      });
   }
   let name = match member.get("nick").and_then(|nick| nick.text()) {
      Some(nick) if !nick.is_empty() => nick,
      _ => cached_user(user).await.username,
   };
   show(&name, &entries)
}

/// Every role of the server.
pub async fn guild(guild_id: u64) -> Result<(), String> {
   let guild = row_value("guilds", &pad(guild_id))
      .await?
      .ok_or("This server is not in Phoenix's cache.")?;
   let entries: Vec<Entry> = sorted_roles(guild_id, &guild)
      .into_iter()
      .map(Entry::role)
      .collect();
   show(&guild_name(&guild), &entries)
}

/// The roles and members a channel's permissions are changed for.
pub async fn channel(channel_id: u64) -> Result<(), String> {
   let rows = sql(
      "SELECT k, CAST(v AS TEXT) AS v FROM channels WHERE k LIKE ? ORDER BY k DESC LIMIT 1"
         .to_owned(),
      vec![format!("%:{}", pad(channel_id))],
   )
   .await?;
   let key = parse_cell_text(&rows, "k").ok_or("This channel is not in Phoenix's cache.")?;
   let guild_id = unpad(key.split(':').next().unwrap_or(""));
   if guild_id == 0 {
      return Err("Permissions only exist in servers.".to_owned());
   }
   let channel = parse_cell_text(&rows, "v")
      .and_then(|text| Value::parse(&text))
      .ok_or("channel is not JSON")?;
   // A thread has no overwrites of its own; it follows its parent channel's.
   let parent = channel
      .get("type")
      .and_then(|kind| kind.unsigned())
      .filter(|kind| u32::try_from(*kind).is_ok_and(|kind| THREADS.contains(&kind)))
      .map(|_| big_optional(channel.get("parent_id")))
      .filter(|parent| *parent != 0);
   let parent = match parent {
      Some(parent) => row_value("channels", &format!("{}:{}", pad(guild_id), pad(parent))).await?,
      None => None,
   };
   let roles = match row_value("guilds", &pad(guild_id)).await? {
      Some(guild) => sorted_roles(guild_id, &guild),
      None => Vec::new(),
   };
   let overwrites = parent
      .as_ref()
      .unwrap_or(&channel)
      .get("permission_overwrites")
      .filter(|value| value.kind() == super::sunbird::plugin::json::Kind::Array)
      .map(|value| value.items())
      .unwrap_or_default();
   let mut ranked = Vec::new();
   let mut members = Vec::new();
   for overwrite in &overwrites {
      let id = big_optional(overwrite.get("id"));
      if id == 0 {
         continue;
      }
      let allow = big_optional(overwrite.get("allow"));
      let deny = big_optional(overwrite.get("deny"));
      if overwrite_kind(overwrite) == Some(1) {
         let user = row_value("users", &pad(id)).await?;
         let text = |key: &str| {
            user
               .as_ref()?
               .get(key)?
               .text()
               .filter(|text| !text.is_empty())
         };
         let avatar = text("avatar").map_or_else(
            || {
               format!(
                  "https://cdn.discordapp.com/embed/avatars/{}.png",
                  (id >> 22) % 6
               )
            },
            |hash| format!("https://cdn.discordapp.com/avatars/{id}/{hash}.webp?size=40"),
         );
         members.push(Entry {
            holder: Holder::User {
               id,
               name: text("username").unwrap_or_else(|| "Unknown User".to_owned()),
               avatar,
            },
            allow,
            deny,
         });
         continue;
      }
      let place = roles.iter().position(|role| role.id == id);
      let role = place.map_or_else(
         || {
            Role {
               id,
               name: "Unknown Role".to_owned(),
               ..Role::default()
            }
         },
         |place| roles[place].clone(),
      );
      ranked.push((place.unwrap_or(usize::MAX), Entry {
         holder: Holder::Role(role),
         allow,
         deny,
      }));
   }
   ranked.sort_by_key(|(place, _)| *place);
   let entries: Vec<Entry> = ranked
      .into_iter()
      .map(|(_, entry)| entry)
      .chain(members)
      .collect();
   let name = channel
      .get("name")
      .and_then(|name| name.text())
      .unwrap_or_default();
   show(&name, &entries)
}
