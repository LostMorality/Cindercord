//! Reading the profile as it is now, and the requests that change it.

use crate::{
   ToJson,
   encoding::{
      self,
      Status,
   },
   preset::{
      Parts,
      Preset,
   },
   sunbird::plugin::{
      discord::get,
      discord_write::{
         Write,
         WriteMethod,
         send,
      },
      host::now,
      http::{
         Method,
         Request,
         fetch,
      },
      json::{
         Kind,
         Value,
      },
   },
};

const CDN: &str = "https://cdn.discordapp.com";
const STATUS_PATH: &str = "/users/@me/settings-proto/1";
/// The original takes the first picture no larger than this.
const MAX_PICTURE: usize = 10 * 1024 * 1024;
const NONE: &str = "null";

/// What the request for the user, or the server member, carries.
const USER_PARTS: [&str; 5] = [
   "globalName",
   "avatarDataUrl",
   "avatarDecoration",
   "nameplate",
   "displayNameStyles",
];
/// What the request for the profile carries.
const PROFILE_PARTS: [&str; 6] = [
   "bio",
   "pronouns",
   "bannerDataUrl",
   "accentColor",
   "themeColors",
   "profileEffect",
];

fn raw(value: Option<Value>) -> String {
   value.map_or_else(|| NONE.to_owned(), |value| value.to_text())
}

fn present(value: Option<Value>) -> Option<Value> {
   value.filter(|value| value.kind() != Kind::Null)
}

fn inner(value: Option<&Value>, key: &str) -> Option<Value> {
   present(value?.get(key))
}

async fn read(path: String) -> Result<Value, String> {
   let response = get(path).await.map_err(|err| err.name().to_owned())?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   Value::parse(&response.body).ok_or_else(|| "the answer is not JSON".to_owned())
}

/// The picture behind `hash` as a data link, at the first size that fits, or
/// the smallest there is.
async fn picture(folder: &str, hash: &str, size: u32) -> Option<String> {
   let (ext, mime) = if hash.starts_with("a_") {
      ("gif", "image/gif")
   } else {
      ("png", "image/png")
   };
   let sizes = [
      format!("?size={size}"),
      format!("?size={}", size / 2),
      String::new(),
   ];
   let mut smallest: Option<Vec<u8>> = None;
   for query in sizes {
      let answer = fetch(Request {
         method:  Method::Get,
         url:     format!("{CDN}/{folder}/{hash}.{ext}{query}"),
         headers: vec![],
         body:    None,
      })
      .await;
      let Ok(answer) = answer else {
         continue;
      };
      if answer.status != 200 {
         continue;
      }
      let fits = answer.body.len() <= MAX_PICTURE;
      if smallest
         .as_ref()
         .is_none_or(|bytes| answer.body.len() < bytes.len())
      {
         smallest = Some(answer.body);
      }
      if fits {
         break;
      }
   }
   smallest.map(|bytes| format!("data:{mime};base64,{}", encoding::encode(&bytes)))
}

/// `of`'s picture under `key` as JSON, read from `folder`. A picture that is set
/// but can't be read fails the whole profile, so no preset saves it as removed.
async fn pictured(
   of: Option<&Value>,
   key: &str,
   folder: &str,
   size: u32,
) -> Result<String, String> {
   let Some(hash) = inner(of, key).and_then(|hash| hash.text()) else {
      return Ok(NONE.to_owned());
   };
   picture(folder, &hash, size)
      .await
      .map(|link| link.to_json())
      .ok_or_else(|| format!("could not download the {key}"))
}

fn decoration(of: Option<&Value>) -> String {
   let Some(data) = inner(of, "avatar_decoration_data") else {
      return NONE.to_owned();
   };
   format!(
      "{{\"asset\":{},\"skuId\":{}}}",
      raw(data.get("asset")),
      raw(data.get("sku_id"))
   )
}

fn nameplate(of: Option<&Value>) -> String {
   let Some(plate) = inner(inner(of, "collectibles").as_ref(), "nameplate") else {
      return NONE.to_owned();
   };
   format!(
      "{{\"skuId\":{},\"asset\":{},\"label\":{},\"palette\":{},\"type\":2}}",
      raw(plate.get("sku_id")),
      raw(plate.get("asset")),
      raw(plate.get("label")),
      raw(plate.get("palette"))
   )
}

/// The effect's id is what Discord's request takes, and the store id is what
/// the original compares.
fn effect(of: Option<&Value>) -> String {
   let Some(effect) = inner(of, "profile_effect") else {
      return NONE.to_owned();
   };
   let id = raw(effect.get("id"));
   let sku = inner(Some(&effect), "sku_id").map_or_else(|| id.clone(), |sku| sku.to_text());
   format!("{{\"id\":{id},\"skuId\":{sku},\"type\":1}}")
}

/// Both spellings of the ids, as the original saves them, or `null` without both.
fn name_styles(styles: Option<&Value>) -> String {
   let id = |snake: &str, camel: &str| {
      inner(styles, snake)
         .or_else(|| inner(styles, camel))
         .filter(|id| id.kind() == Kind::Number)
         .map(|id| id.to_text())
   };
   let (Some(font), Some(effect)) = (id("font_id", "fontId"), id("effect_id", "effectId")) else {
      return NONE.to_owned();
   };
   let colors = inner(styles, "colors").map_or_else(|| "[]".to_owned(), |colors| colors.to_text());
   format!(
      "{{\"fontId\":{font},\"effectId\":{effect},\"font_id\":{font},\"effect_id\":{effect},\
       \"colors\":{colors}}}"
   )
}

async fn settings() -> Result<Vec<u8>, String> {
   read(STATUS_PATH.to_owned())
      .await?
      .get("settings")
      .and_then(|text| text.text())
      .and_then(|text| encoding::decode(&text))
      .ok_or_else(|| "the status settings can't be read".to_owned())
}

fn status_json(status: &Status) -> String {
   format!(
      "{{\"text\":{},\"emojiId\":\"{}\",\"emojiName\":{},\"expiresAtMs\":\"{}\"}}",
      status.text.to_json(),
      status.emoji_id,
      status.emoji_name.to_json(),
      status.expires
   )
}

fn status_of(value: Option<&Value>) -> Status {
   let text = |key| {
      inner(value, key)
         .and_then(|text| text.text())
         .unwrap_or_default()
   };
   let number = |key| {
      inner(value, key)
         .and_then(|id| id.unsigned())
         .unwrap_or_default()
   };
   Status {
      text:       text("text"),
      emoji_id:   number("emojiId"),
      emoji_name: text("emojiName"),
      expires:    number("expiresAtMs"),
   }
}

async fn main_parts(me: u64) -> Result<Parts, String> {
   let user = read("/users/@me".to_owned()).await?;
   let about = read(format!("/users/{me}/profile?with_mutual_guilds=false")).await?;
   let profile = present(about.get("user_profile"));
   let (user, profile) = (Some(&user), profile.as_ref());
   let avatar = pictured(user, "avatar", &format!("avatars/{me}"), 512).await?;
   let banner = pictured(user, "banner", &format!("banners/{me}"), 1024).await?;
   let mut parts = Parts::default();
   parts.set("avatarDataUrl", avatar);
   parts.set("bannerDataUrl", banner);
   parts.set("bio", raw(inner(profile, "bio").or_else(|| inner(user, "bio"))));
   parts.set("accentColor", raw(inner(profile, "accent_color")));
   parts.set("themeColors", raw(inner(profile, "theme_colors")));
   parts.set("globalName", raw(inner(user, "global_name")));
   parts.set("pronouns", raw(inner(profile, "pronouns")));
   parts.set("avatarDecoration", decoration(user));
   parts.set("profileEffect", effect(profile));
   parts.set("nameplate", nameplate(user));
   let tag = inner(user, "primary_guild");
   let shown = inner(tag.as_ref(), "identity_enabled").and_then(|on| on.boolean());
   let tag = tag.filter(|_| shown != Some(false));
   parts.set("primaryGuildId", raw(inner(tag.as_ref(), "identity_guild_id")));
   // Left out when it can't be read, so loading the preset leaves the status alone.
   let status = settings()
      .await
      .ok()
      .and_then(|settings| encoding::read_status(&settings));
   if let Some(status) = status {
      parts.set("customStatus", status_json(&status));
   }
   let styles = inner(user, "display_name_styles");
   parts.set("displayNameStyles", name_styles(styles.as_ref()));
   Ok(parts)
}

async fn server_parts(me: u64, guild: u64) -> Result<Parts, String> {
   let path = format!("/users/{me}/profile?with_mutual_guilds=false&guild_id={guild}");
   let about = read(path).await?;
   let user = present(about.get("user"));
   let member = present(about.get("guild_member"));
   let profile = present(about.get("guild_member_profile"));
   let (user, member, profile) = (user.as_ref(), member.as_ref(), profile.as_ref());
   let own = format!("guilds/{guild}/users/{me}");
   let avatar = if inner(member, "avatar").is_some() {
      pictured(member, "avatar", &format!("{own}/avatars"), 512).await?
   } else {
      pictured(user, "avatar", &format!("avatars/{me}"), 512).await?
   };
   let bannered = if inner(member, "banner").is_some() {
      member
   } else {
      profile
   };
   let banner = if inner(bannered, "banner").is_some() {
      pictured(bannered, "banner", &format!("{own}/banners"), 1024).await?
   } else {
      pictured(user, "banner", &format!("banners/{me}"), 1024).await?
   };
   let mut parts = Parts::default();
   parts.set("avatarDataUrl", avatar);
   parts.set("bannerDataUrl", banner);
   parts.set("bio", raw(inner(profile, "bio")));
   parts.set("accentColor", raw(inner(profile, "accent_color")));
   parts.set("themeColors", raw(inner(profile, "theme_colors")));
   parts.set("globalName", raw(inner(member, "nick")));
   parts.set("pronouns", raw(inner(profile, "pronouns")));
   parts.set("avatarDecoration", decoration(member));
   parts.set("profileEffect", effect(profile));
   parts.set("nameplate", nameplate(member));
   parts.set("primaryGuildId", NONE.to_owned());
   parts.set("customStatus", NONE.to_owned());
   let styles = inner(member, "display_name_styles");
   let styles = styles.or_else(|| inner(user, "display_name_styles"));
   parts.set("displayNameStyles", name_styles(styles.as_ref()));
   Ok(parts)
}

pub async fn current(me: u64, guild: Option<u64>) -> Result<Parts, String> {
   match guild {
      Some(guild) => server_parts(me, guild).await,
      None => main_parts(me).await,
   }
}

/// A picture part as a request takes it: a data link, or `null` for none.
fn image(parts: &Parts, key: &str) -> String {
   parts
      .text(key)
      .filter(|link| link.starts_with("data:"))
      .map_or_else(|| NONE.to_owned(), |link| link.to_json())
}

fn id_text(parts: &Parts, part: &str, key: &str) -> Option<String> {
   let id = present(parts.value(part)?.get(key))?;
   id.text()
      .or_else(|| id.unsigned().map(|id| id.to_string()))
      .filter(|id| !id.is_empty())
}

/// The parts of `preset` that differ from `current`, by the original's rules.
pub fn changes(preset: &Preset, current: &Parts, server: bool) -> Parts {
   let mut changed = Parts::default();
   let wanted = &preset.parts;
   let text = |parts: &Parts, key| parts.text(key).unwrap_or_default();
   for key in ["avatarDataUrl", "bannerDataUrl"] {
      let picture = image(wanted, key);
      if wanted.get(key).is_some() && picture != image(current, key) {
         changed.set(key, picture);
      }
   }
   for key in ["bio", "pronouns"] {
      if text(wanted, key) != text(current, key) {
         changed.set(key, text(wanted, key).to_json());
      }
   }
   if let Some(name) = wanted.get("globalName")
      && text(wanted, "globalName") != text(current, "globalName")
   {
      changed.set("globalName", name.to_owned());
   }
   for (part, keys) in [
      ("avatarDecoration", &["skuId", "asset"][..]),
      ("nameplate", &["skuId", "asset"][..]),
      ("profileEffect", &["skuId"][..]),
   ] {
      if let Some(json) = wanted.get(part)
         && keys
            .iter()
            .any(|key| id_text(wanted, part, key) != id_text(current, part, key))
      {
         changed.set(part, json.to_owned());
      }
   }
   if wanted.get("displayNameStyles").is_some() {
      let styles = name_styles(present(wanted.value("displayNameStyles")).as_ref());
      if Some(styles.as_str()) != current.get("displayNameStyles") {
         changed.set("displayNameStyles", styles);
      }
   }
   for key in ["accentColor", "themeColors", "primaryGuildId"] {
      if let Some(json) = wanted.get(key)
         && Some(json) != current.get(key)
         && !(server && key == "primaryGuildId")
      {
         changed.set(key, json.to_owned());
      }
   }
   changed
}

/// Sets the preset's custom status when it differs from the one shown. Like the
/// original's, this doesn't wait for a save. `false` when there was nothing to
/// set.
pub async fn set_status(preset: &Preset, current: &Parts) -> Result<bool, String> {
   if preset.parts.get("customStatus").is_none() {
      return Ok(false);
   }
   let wanted = status_of(present(preset.parts.value("customStatus")).as_ref());
   if wanted == status_of(present(current.value("customStatus")).as_ref()) {
      return Ok(false);
   }
   let settings = encoding::with_status(&settings().await?, &wanted, now())
      .ok_or_else(|| "the status settings can't be read".to_owned())?;
   let body = format!("{{\"settings\":\"{}\"}}", encoding::encode(&settings));
   request(WriteMethod::Patch, STATUS_PATH.to_owned(), body).await?;
   Ok(true)
}

async fn request(method: WriteMethod, path: String, body: String) -> Result<(), String> {
   let answer = send(Write {
      method,
      path,
      body: Some(body),
   })
   .await
   .map_err(|err| err.name().to_owned())?;
   match answer.status {
      200..=299 => Ok(()),
      429 => Err("Discord is rate limiting profile changes, try again later".to_owned()),
      status => {
         let why = Value::parse(&answer.body)
            .and_then(|json| json.get("message"))
            .and_then(|text| text.text());
         Err(why.unwrap_or_else(|| format!("HTTP {status}")))
      },
   }
}

/// What the request's body calls `part`, with its value.
fn written(parts: &Parts, part: &str, server: bool) -> String {
   let json = parts.get(part).unwrap_or(NONE);
   let id = |key| id_text(parts, part, key).map(|id| id.to_json());
   let sku = || id("skuId").unwrap_or_else(|| NONE.to_owned());
   match part {
      "globalName" if server => format!("\"nick\":{json}"),
      "globalName" => format!("\"global_name\":{json}"),
      "avatarDataUrl" => format!("\"avatar\":{json}"),
      "bannerDataUrl" => format!("\"banner\":{json}"),
      "avatarDecoration" => format!("\"avatar_decoration_sku_id\":{}", sku()),
      "nameplate" if server && json == NONE => "\"collectibles\":{\"nameplate\":null}".to_owned(),
      "nameplate" if server => {
         format!("\"collectibles\":{{\"nameplate\":{{\"sku_id\":{}}}}}", sku())
      },
      "nameplate" => format!("\"nameplate_sku_id\":{}", sku()),
      "displayNameStyles" => {
         let styles = present(parts.value(part));
         let of = |key| raw(inner(styles.as_ref(), key));
         format!(
            "\"display_name_font_id\":{},\"display_name_effect_id\":{},\"display_name_colors\":{}",
            of("font_id"),
            of("effect_id"),
            of("colors")
         )
      },
      "accentColor" => format!("\"accent_color\":{json}"),
      "themeColors" => format!("\"theme_colors\":{json}"),
      "profileEffect" => format!("\"profile_effect_id\":{}", id("id").unwrap_or_else(sku)),
      _ => format!("{}:{json}", part.to_json()),
   }
}

/// Saves `pending`, taking out each part Discord accepted, so only what failed
/// is left to try again.
pub async fn save(pending: &mut Parts, guild: Option<u64>) -> Result<(), String> {
   let (user, profile) = guild.map_or_else(
      || ("/users/@me".to_owned(), "/users/@me/profile".to_owned()),
      |guild| {
         (
            format!("/guilds/{guild}/members/@me"),
            format!("/guilds/{guild}/profile/@me"),
         )
      },
   );
   let mut result = Ok(());
   for (path, names) in [(user, &USER_PARTS[..]), (profile, &PROFILE_PARTS[..])] {
      let body = names
         .iter()
         .filter(|part| pending.get(part).is_some())
         .map(|part| written(pending, part, guild.is_some()))
         .collect::<Vec<_>>()
         .join(",");
      if body.is_empty() {
         continue;
      }
      match request(WriteMethod::Patch, path, format!("{{{body}}}")).await {
         Ok(()) => names.iter().for_each(|part| pending.remove(part)),
         Err(why) => result = Err(why),
      }
   }
   if let Some(tag) = pending.get("primaryGuildId") {
      let body = format!(
         "{{\"identity_guild_id\":{tag},\"identity_enabled\":{}}}",
         tag != NONE
      );
      match request(WriteMethod::Put, "/users/@me/clan".to_owned(), body).await {
         Ok(()) => pending.remove("primaryGuildId"),
         Err(why) => result = Err(why),
      }
   }
   result
}
