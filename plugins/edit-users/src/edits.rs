//! What the user changed about people, and putting it on Discord's objects.

use std::collections::BTreeMap;

use crate::{
   pictures::Picture,
   FromJson,
   ToJson,
   sunbird::plugin::{
      gateway::Payload,
      json::{
         Kind,
         Value,
      },
      log::{
         Level,
         write,
      },
      storage,
   },
};

const STORE_KEY: &str = "edits";
/// Deep enough for a member list update's `ops[].items[].member.user`.
const DEPTH_MAX: u8 = 8;
/// Discord's font for a name without one of its own, and its flat color effect.
const PLAIN_FONT: u64 = 11;
const FLAT_COLOR: u64 = 1;
const PROFILE_EFFECT: u64 = 1;
const PROFILE_FRAME: u64 = 3;

/// The original's flags, by its numbers.
pub const PREFER_SERVER_NICKS: u64 = 1 << 0;
pub const DISABLE_NICKS: u64 = 1 << 1;
pub const KEEP_SERVER_AVATAR: u64 = 1 << 2;
pub const DISABLE_SERVER_AVATARS: u64 = 1 << 3;
pub const KEEP_SERVER_BANNER: u64 = 1 << 4;
pub const DISABLE_SERVER_BANNERS: u64 = 1 << 5;
pub const OVERRIDE_ROLE_COLOR: u64 = 1 << 6;
pub const USE_DEFAULT_AVATAR: u64 = 1 << 7;

/// Read on every object walked: what tells who it is about, then the keys under
/// which Discord nests people in the payloads hooked.
const HEAD: usize = 6;
const AUTHOR: usize = HEAD;
const USER: usize = HEAD + 1;
const MEMBER: usize = HEAD + 2;
const GUILD_MEMBER: usize = HEAD + 3;
const KEYS: [&str; 24] = [
   "id",
   "username",
   "roles",
   "user_id",
   "user_profile",
   "guild_member_profile",
   "author",
   "user",
   "member",
   "guild_member",
   "users",
   "mentions",
   "referenced_message",
   "message_snapshots",
   "message",
   "messages",
   "members",
   "recipients",
   "relationships",
   "private_channels",
   "ops",
   "items",
   "item",
   "added_members",
];

/// What an edit may cover on a user besides the display name.
const COVERED: [&str; 5] = [
   "avatar",
   "banner",
   "avatar_decoration_data",
   "collectibles",
   "display_name_styles",
];

#[derive(Clone, Debug, PartialEq, Eq, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
pub struct Cosmetic {
   #[json(rename = "skuId")]
   pub sku:     String,
   pub name:    Option<String>,
   pub asset:   Option<String>,
   pub label:   Option<String>,
   pub palette: Option<String>,
}

#[derive(Clone, Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
pub struct Edit {
   #[json(default)]
   pub name:         String,
   /// The display name Discord last sent, kept because the client's cache
   /// holds the edited one from the first rewrite on.
   pub original:     Option<String>,
   /// Six hex digits, as the banner's.
   #[json(default)]
   pub color:        String,
   #[json(rename = "bannerColor", default)]
   pub banner_color: String,
   #[json(default)]
   pub avatar:       Picture,
   #[json(default)]
   pub banner:       Picture,
   #[json(default)]
   pub pronouns:     String,
   pub decoration:   Option<Cosmetic>,
   pub effect:       Option<Cosmetic>,
   pub nameplate:    Option<Cosmetic>,
   pub frame:        Option<Cosmetic>,
   /// The original's name for a message tag.
   #[json(default)]
   pub tag:          String,
   #[json(default)]
   pub flags:        u64,
   /// The JSON Discord last sent for each of [`COVERED`].
   #[json(default)]
   pub real:         BTreeMap<String, String>,
}

/// A user object as Discord sent it.
pub struct Seen {
   id:     u64,
   name:   Option<String>,
   fields: Vec<(&'static str, String)>,
}

impl Seen {
   pub fn of(id: u64, user: &Value) -> Self {
      let fields = COVERED
         .into_iter()
         .filter_map(|key| Some((key, user.get(key)?.to_text())))
         .collect();
      Self {
         id,
         name: user.get("global_name").and_then(|name| name.text()),
         fields,
      }
   }
}

fn holds(value: &Value, key: &str) -> bool {
   value
      .get(key)
      .is_some_and(|found| found.kind() != Kind::Null)
}

pub fn hex(color: &str) -> Option<u32> {
   (color.len() == 6)
      .then(|| u32::from_str_radix(color, 16).ok())
      .flatten()
}

impl Edit {
   pub fn is_blank(&self) -> bool {
      [
         &self.name,
         &self.color,
         &self.banner_color,
         &self.pronouns,
         &self.tag,
      ]
      .into_iter()
      .all(String::is_empty)
         && [&self.decoration, &self.effect, &self.nameplate, &self.frame]
            .into_iter()
            .all(Option::is_none)
         && self.avatar.is_blank()
         && self.banner.is_blank()
         && self.flags == 0
   }

   /// The client's names for the pictures it holds.
   pub fn names(&self) -> [Option<String>; 4] {
      [
         self.avatar.link.clone(),
         self.avatar.file.clone(),
         self.banner.link.clone(),
         self.banner.file.clone(),
      ]
   }

   pub const fn has(&self, flag: u64) -> bool {
      self.flags & flag != 0
   }

   /// Notes what Discord sent, so a reset restores it, and tells whether that
   /// is news.
   pub fn learn(&mut self, seen: Seen) -> bool {
      let mut changed = self.original != seen.name;
      self.original = seen.name;
      for (key, json) in seen.fields {
         if self.real.get(key) != Some(&json) {
            self.real.insert(key.to_owned(), json);
            changed = true;
         }
      }
      changed
   }

   fn decoration_json(&self) -> Option<String> {
      let item = self.decoration.as_ref()?;
      Some(format!(
         "{{\"asset\":{},\"sku_id\":{},\"expires_at\":null}}",
         item.asset.as_ref()?.to_json(),
         item.sku.to_json()
      ))
   }

   fn nameplate_json(&self) -> Option<String> {
      let item = self.nameplate.as_ref()?;
      Some(format!(
         "{{\"nameplate\":{{\"sku_id\":{},\"asset\":{},\"label\":{},\"palette\":{},\"expires_at\":\
          null}}}}",
         item.sku.to_json(),
         item.asset.as_ref()?.to_json(),
         item.label.clone().unwrap_or_default().to_json(),
         item.palette.clone().unwrap_or_default().to_json()
      ))
   }

   fn styles_json(&self, on: &Value) -> Option<String> {
      let color = hex(&self.color)?;
      let font = on
         .get("display_name_styles")
         .and_then(|styles| styles.get("font_id")?.unsigned())
         .unwrap_or(PLAIN_FONT);
      Some(format!(
         "{{\"font_id\":{font},\"effect_id\":{FLAT_COLOR},\"colors\":[{color}]}}"
      ))
   }

   pub fn apply_user(&self, user: &Value) {
      if !self.name.is_empty() {
         user.set("global_name", &self.name.to_json());
      }
      if self.has(USE_DEFAULT_AVATAR) {
         user.set("avatar", "null");
      } else if let Some(name) = self.avatar.name() {
         user.set("avatar", &name.to_json());
      }
      if let Some(name) = self.banner.name()
         && user.get("banner").is_some()
      {
         user.set("banner", &name.to_json());
      }
      for (key, json) in [
         ("avatar_decoration_data", self.decoration_json()),
         ("collectibles", self.nameplate_json()),
         ("display_name_styles", self.styles_json(user)),
      ] {
         if let Some(json) = json {
            user.set(key, &json);
         }
      }
   }

   /// Puts back what Discord last sent for `user`.
   pub fn restore_user(&self, user: &Value) {
      user.set("global_name", &self.original.to_json());
      for (key, json) in &self.real {
         user.set(key, json);
      }
   }

   /// The person as a member of one server, whose own looks Discord prefers.
   pub fn apply_member(&self, member: &Value) {
      let renamed = !self.name.is_empty() && !self.has(PREFER_SERVER_NICKS);
      if (self.has(DISABLE_NICKS) || renamed) && holds(member, "nick") {
         member.set("nick", "null");
      }
      let covered = self.avatar.name().is_some() && !self.has(KEEP_SERVER_AVATAR);
      if (covered || self.has(DISABLE_SERVER_AVATARS | USE_DEFAULT_AVATAR))
         && holds(member, "avatar")
      {
         member.set("avatar", "null");
      }
      if self.hides_server_banner() && holds(member, "banner") {
         member.set("banner", "null");
      }
      for (key, json) in [
         ("avatar_decoration_data", self.decoration_json()),
         ("collectibles", self.nameplate_json()),
         ("display_name_styles", self.styles_json(member)),
      ] {
         if let Some(json) = json
            && holds(member, key)
         {
            member.set(key, &json);
         }
      }
   }

   fn hides_server_banner(&self) -> bool {
      self.has(DISABLE_SERVER_BANNERS)
         || (self.banner.name().is_some() && !self.has(KEEP_SERVER_BANNER))
   }

   fn apply_profile(&self, profile: &Value, server: bool) {
      if !self.pronouns.is_empty() {
         profile.set("pronouns", &self.pronouns.to_json());
      }
      if let Some(color) = hex(&self.banner_color) {
         profile.set("accent_color", &color.to_string());
         let theme = profile
            .get("theme_colors")
            .map(|colors| colors.items())
            .unwrap_or_default();
         if !theme.is_empty() {
            let rest = theme.iter().skip(1).map(|color| color.to_text());
            let colors = std::iter::once(color.to_string())
               .chain(rest)
               .collect::<Vec<_>>();
            profile.set("theme_colors", &format!("[{}]", colors.join(",")));
         }
      }
      if server {
         if self.hides_server_banner() {
            profile.set("banner", "null");
         }
      } else if let Some(name) = self.banner.name() {
         profile.set("banner", &name.to_json());
      }
      if let Some(effect) = &self.effect {
         let sku = effect.sku.to_json();
         profile.set(
            "profile_effect",
            &format!("{{\"id\":{sku},\"sku_id\":{sku},\"expires_at\":null}}"),
         );
      }
      let worn = [(PROFILE_EFFECT, &self.effect), (PROFILE_FRAME, &self.frame)];
      if worn.iter().all(|(_, item)| item.is_none()) {
         return;
      }
      let replaced = |kind: Option<u64>| {
         worn
            .iter()
            .any(|(own, item)| item.is_some() && kind == Some(*own))
      };
      let items = profile
         .get("collectibles")
         .map(|list| list.items())
         .unwrap_or_default();
      let kept = items
         .iter()
         .filter(|item| !replaced(item.get("type").and_then(|kind| kind.unsigned())))
         .map(|item| item.to_text());
      let own = worn.iter().filter_map(|(kind, item)| {
         let sku = item.as_ref()?.sku.to_json();
         Some(format!(
            "{{\"type\":{kind},\"sku_id\":{sku},\"expires_at\":null}}"
         ))
      });
      let list = kept.chain(own).collect::<Vec<_>>();
      profile.set("collectibles", &format!("[{}]", list.join(",")));
   }
}

/// Trims `text` to at most `most` characters, None when nothing is left.
pub fn clean(text: &str, most: usize) -> Option<String> {
   let name = text
      .trim()
      .chars()
      .filter(|char| !char.is_control())
      .take(most)
      .collect::<String>();
   let name = name.trim_end();
   (!name.is_empty()).then(|| name.to_owned())
}

#[derive(Default)]
pub struct Edits(pub BTreeMap<u64, Edit>);

impl Edits {
   pub fn load() -> Self {
      let stored = storage::get(STORE_KEY)
         .and_then(|text| BTreeMap::<String, Edit>::parse(&text))
         .unwrap_or_default();
      Self(
         stored
            .into_iter()
            .filter(|(_, edit)| !edit.is_blank())
            .filter_map(|(id, edit)| Some((id.parse().ok()?, edit)))
            .collect(),
      )
   }

   pub fn save(&self) {
      let stored = self
         .0
         .iter()
         .map(|(id, edit)| (id.to_string(), edit))
         .collect::<BTreeMap<_, _>>();
      if let Err(err) = storage::set(STORE_KEY, &stored.to_json()) {
         write(Level::Warn, &format!("saving edits: {err:?}"));
      }
   }

   /// Puts the edits on everyone in `value`, and keeps what Discord sent.
   pub fn rewrite(&mut self, value: &Value, me: Option<u64>) {
      let mut seen = Vec::new();
      self.walk(value, me, 0, &mut seen);
      let mut changed = false;
      for user in seen {
         if let Some(edit) = self.0.get_mut(&user.id) {
            changed |= edit.learn(user);
         }
      }
      if changed {
         self.save();
      }
   }

   /// Follows only the keys that hold people.
   fn walk(&self, value: &Value, me: Option<u64>, depth: u8, seen: &mut Vec<Seen>) {
      if depth > DEPTH_MAX {
         return;
      }
      match value.kind() {
         Kind::Array => {
            for item in value.items() {
               self.walk(&item, me, depth + 1, seen);
            }
         },
         Kind::Object => {
            let mut fields = value.fields(&KEYS.map(str::to_owned));
            fields.resize_with(KEYS.len(), || None);
            let number = |at: usize| fields[at].as_ref()?.unsigned();
            let about = |at: usize| fields[at].as_ref()?.get("id")?.unsigned();
            let edit_of = |id: Option<u64>| self.0.get(&id.filter(|id| me != Some(*id))?);

            let own = fields[1].is_some().then(|| number(0)).flatten();
            if let (Some(id), Some(edit)) = (own, edit_of(own)) {
               seen.push(Seen::of(id, value));
               edit.apply_user(value);
            }
            let beside = own.or_else(|| about(AUTHOR)).or_else(|| about(USER));
            if let Some(member) = &fields[MEMBER]
               && let Some(edit) = edit_of(beside)
            {
               edit.apply_member(member);
            }
            if fields[2].is_some()
               && let Some(edit) = edit_of(number(3).or_else(|| about(USER)))
            {
               edit.apply_member(value);
            }
            if let Some(edit) = edit_of(about(USER)) {
               if let Some(member) = &fields[GUILD_MEMBER] {
                  edit.apply_member(member);
               }
               for (at, server) in [(4, false), (5, true)] {
                  if let Some(profile) = &fields[at]
                     && profile.kind() == Kind::Object
                  {
                     edit.apply_profile(profile, server);
                  }
               }
            }
            for child in fields.into_iter().skip(HEAD).flatten() {
               self.walk(&child, me, depth + 1, seen);
            }
         },
         _ => {},
      }
   }

   /// Whether a message event names anyone edited as its author, in its
   /// mentions or as the author it replies to, read before walking it.
   pub fn involves(&self, payload: &Payload) -> bool {
      if payload.author().is_some_and(|id| self.0.contains_key(&id)) {
         return true;
      }
      let mut fields = payload
         .json()
         .fields(&["mentions".to_owned(), "referenced_message".to_owned()])
         .into_iter();
      let mentions = fields
         .next()
         .flatten()
         .map(|list| list.items())
         .unwrap_or_default();
      let quoted = fields
         .next()
         .flatten()
         .and_then(|message| message.get("author")?.get("id")?.unsigned());
      mentions
         .iter()
         .filter_map(|user| user.get("id")?.unsigned())
         .chain(quoted)
         .any(|id| self.0.contains_key(&id))
   }
}
