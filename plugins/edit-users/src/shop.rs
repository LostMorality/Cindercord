//! Looking up what someone wears, or an item of Discord's shop.

use crate::{
   edits::Cosmetic,
   sunbird::plugin::{
      discord::get,
      json::{
         Kind,
         Value,
      },
   },
};

/// Discord's numbers for its collectibles, which are the places in [`Worn`].
pub const DECORATION: usize = 0;
pub const EFFECT: usize = 1;
pub const NAMEPLATE: usize = 2;
pub const KINDS: usize = 4;

pub type Worn = [Option<Cosmetic>; KINDS];

pub fn snowflake(text: &str) -> bool {
   (17..=20).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// The SKU in a shop share link, or one typed as it is.
pub fn sku_in(input: &str) -> Option<String> {
   if snowflake(input) {
      return Some(input.to_owned());
   }
   let rest = input.strip_prefix("https://")?;
   let (host, rest) = rest.split_once('/')?;
   let host = ["canary.", "ptb.", "www."]
      .into_iter()
      .find_map(|sub| host.strip_prefix(sub))
      .unwrap_or(host);
   let hash = rest.strip_prefix("shop")?;
   let sku = hash.split_once('#')?.1.strip_prefix("itemSkuId=")?;
   (host == "discord.com" && snowflake(sku)).then(|| sku.to_owned())
}

fn text(value: &Value, key: &str) -> Option<String> {
   value
      .get(key)
      .and_then(|text| text.text())
      .filter(|text| !text.is_empty())
}

fn wearing(value: Option<Value>) -> Option<Value> {
   value.filter(|value| value.kind() == Kind::Object)
}

fn cosmetic(item: &Value, sku: String) -> Cosmetic {
   Cosmetic {
      sku,
      name: None,
      asset: text(item, "asset"),
      label: text(item, "label"),
      palette: text(item, "palette"),
   }
}

async fn read(path: String) -> Result<(u16, Option<Value>), String> {
   let response = get(path).await.map_err(|err| err.name().to_owned())?;
   Ok((response.status, Value::parse(&response.body)))
}

/// The cosmetics of the shop item `sku`, or of all its product has where none
/// is that very item. None when the shop doesn't have it.
pub async fn product(sku: &str) -> Result<Option<Worn>, String> {
   let (status, body) = read(format!("/collectibles-products/{sku}?include_bundles=true")).await?;
   if status != 200 {
      return Err(format!("HTTP {status}"));
   }
   let Some(body) = body else {
      return Ok(None);
   };
   let name = text(&body, "name");
   let items = body
      .get("items")
      .map(|items| items.items())
      .unwrap_or_default();
   let is_asked = |item: &Value| text(item, "sku_id").as_deref() == Some(sku);
   let any = items.iter().any(is_asked);
   let mut worn = Worn::default();
   for item in items.iter().filter(|item| !any || is_asked(item)) {
      let kind = item
         .get("type")
         .and_then(|kind| kind.unsigned())
         .and_then(|kind| usize::try_from(kind).ok())
         .filter(|kind| *kind < KINDS);
      if let (Some(kind), Some(sku)) = (kind, text(item, "sku_id"))
         && worn[kind].is_none()
      {
         worn[kind] = Some(Cosmetic {
            name: name.clone(),
            ..cosmetic(item, sku)
         });
      }
   }
   Ok(Some(worn))
}

fn read_worn(worn: &mut Worn, profile: Option<Value>, user: Option<Value>) {
   let (profile, user) = (wearing(profile), wearing(user));
   let items = profile
      .as_ref()
      .and_then(|profile| profile.get("collectibles"))
      .map(|items| items.items())
      .unwrap_or_default();
   for (kind, slot) in worn.iter_mut().enumerate() {
      let item = items.iter().find(|item| {
         item
            .get("type")
            .and_then(|own| own.unsigned())
            .is_some_and(|own| own == kind as u64)
      });
      let shown = match kind {
         DECORATION => {
            user
               .as_ref()
               .and_then(|user| user.get("avatar_decoration_data"))
         },
         NAMEPLATE => {
            user
               .as_ref()
               .and_then(|user| wearing(user.get("collectibles"))?.get("nameplate"))
         },
         _ => None,
      };
      let shown = wearing(shown);
      let effect = (kind == EFFECT)
         .then(|| wearing(profile.as_ref()?.get("profile_effect")))
         .flatten();
      let sku = item
         .and_then(|item| text(item, "sku_id"))
         .or_else(|| text(shown.as_ref()?, "sku_id"))
         .or_else(|| {
            let effect = effect.as_ref()?;
            text(effect, "sku_id").or_else(|| text(effect, "id"))
         });
      let Some(sku) = sku else {
         continue;
      };
      let details = shown
         .as_ref()
         .filter(|shown| text(shown, "sku_id").as_ref() == Some(&sku))
         .or(item);
      *slot = details
         .map(|details| cosmetic(details, sku.clone()))
         .or_else(|| {
            Some(Cosmetic {
               sku,
               name: None,
               asset: None,
               label: None,
               palette: None,
            })
         });
   }
}

/// What `user` wears, in the server looked at first.
pub async fn worn_by(user: &str, guild: Option<u64>) -> Result<Worn, String> {
   let path = format!("/users/{user}/profile?with_mutual_guilds=false");
   let (mut status, mut body) = match guild {
      Some(guild) => read(format!("{path}&guild_id={guild}")).await?,
      None => read(path.clone()).await?,
   };
   if guild.is_some() && matches!(status, 403 | 404) {
      (status, body) = read(path).await?;
   }
   let body = body
      .filter(|_| status == 200)
      .ok_or_else(|| format!("HTTP {status}"))?;
   let mut worn = Worn::default();
   read_worn(&mut worn, body.get("user_profile"), body.get("user"));
   read_worn(
      &mut worn,
      body.get("guild_member_profile"),
      body.get("guild_member"),
   );
   // A decoration or nameplate is drawn from its picture, which the profile
   // may leave out.
   for kind in [DECORATION, NAMEPLATE] {
      let Some(sku) = worn[kind]
         .as_ref()
         .filter(|item| item.asset.is_none())
         .map(|item| item.sku.clone())
      else {
         continue;
      };
      worn[kind] = product(&sku)
         .await
         .ok()
         .flatten()
         .and_then(|mut found| found[kind].take())
         .filter(|item| item.sku == sku && item.asset.is_some());
   }
   Ok(worn)
}
