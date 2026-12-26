//! The account's servers and their sounds, as Discord's own stores hold them
//! for the original.

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use crate::{
   DEFAULTS_SOURCE,
   DEFAULTS_TITLE,
   Item,
   LISTEN_READY,
   LISTEN_SOUNDS,
   NEW_GUILD_SOUND_SLOTS,
   PERM_ADMINISTRATOR,
   PERM_CREATE_GUILD_EXPRESSIONS,
   Verb,
   all_of,
   api,
   both,
   sound_item,
   sound_list,
   sunbird::plugin::{
      gateway::{
         Filter,
         Payload,
         Subscription,
         subscribe,
      },
      json::Value as Json,
      log::{
         Level,
         write,
      },
      stores::{
         Cell as Stored,
         sql,
      },
   },
   window,
};

/// Requests to Discord out at once while the sounds load.
const AT_ONCE: usize = 4;

/// What Discord tells when a server's sounds change.
const CHANGES: [&str; 4] = [
   "GUILD_SOUNDBOARD_SOUND_CREATE",
   "GUILD_SOUNDBOARD_SOUND_UPDATE",
   "GUILD_SOUNDBOARD_SOUND_DELETE",
   "GUILD_SOUNDBOARD_SOUNDS_UPDATE",
];

#[derive(Clone)]
pub struct Guild {
   pub id:      u64,
   pub name:    String,
   /// The hash of its picture.
   pub icon:    Option<String>,
   /// Whether the account may add sounds to it.
   pub allowed: bool,
   /// None until something tells its boosts.
   slots:       Option<u32>,
   /// Whether Discord's limit for it is raised.
   raised:      bool,
   /// False when Discord lists no soundboard among its features.
   sounding:    bool,
}

impl Guild {
   pub fn slots(&self) -> u32 {
      self
         .slots
         .unwrap_or_else(|| slots(0, self.raised, NEW_GUILD_SOUND_SLOTS))
   }
}

/// One entry of the picker's server list.
#[derive(Clone)]
pub struct Group {
   pub id:     u64,
   pub name:   String,
   pub icon:   Option<String>,
   pub sounds: Vec<Item>,
}

#[derive(Default)]
struct Library {
   guilds:  Vec<Guild>,
   sounds:  HashMap<u64, Vec<Item>>,
   /// The servers whose sounds may have changed unseen, so they load again.
   stale:   HashSet<u64>,
   /// The servers whose sounds are on their way.
   loading: HashSet<u64>,
   hooks:   Vec<Subscription>,
   /// Whether changes to the sounds arrive, so what is here stays true.
   live:    bool,
}

impl Library {
   fn lacks(&self, id: u64) -> bool {
      !self.sounds.contains_key(&id) || self.stale.contains(&id)
   }

   /// Has every server's sounds load again. Until then the old ones show.
   fn distrust(&mut self) {
      self.stale.extend(self.sounds.keys().chain(&self.loading));
   }
}

thread_local! {
   static LIBRARY: RefCell<Library> = RefCell::default();
}

/// Sound slots: 8, more with boosts, 200 with Discord's raised limit.
/// `counted` is what the server's own limits come to, where they are known.
fn slots(tier: i64, raised: bool, counted: u32) -> u32 {
   let boosted = match tier {
      1 => 24,
      2 => 36,
      3 => 48,
      _ => NEW_GUILD_SOUND_SLOTS,
   };
   boosted.max(counted).max(if raised { 200 } else { 0 })
}

fn has_feature(guild: &Json, name: &str) -> Option<bool> {
   Some(
      guild
         .get("features")?
         .items()
         .iter()
         .any(|feature| feature.text().as_deref() == Some(name)),
   )
}

/// The sound slots of a server as `GET /guilds/{id}` answers it.
pub fn slots_for(guild: &Json) -> u32 {
   let extra = guild
      .get("premium_features")
      .and_then(|features| features.get("additional_sound_slots")?.unsigned())
      .and_then(|extra| u32::try_from(extra).ok())
      .unwrap_or(0);
   slots(
      guild
         .get("premium_tier")
         .and_then(|tier| tier.integer())
         .unwrap_or(0),
      has_feature(guild, "MORE_SOUNDBOARD") == Some(true),
      NEW_GUILD_SOUND_SLOTS.saturating_add(extra),
   )
}

fn varint(proto: &mut &[u8]) -> Option<u64> {
   let mut value = 0_u64;
   for shift in (0..64).step_by(7) {
      let (&byte, rest) = proto.split_first()?;
      *proto = rest;
      value |= u64::from(byte & 0x7F) << shift;
      if byte < 0x80 {
         return Some(value);
      }
   }
   None
}

/// The length-delimited fields `number` of `proto`, up to the first it can't
/// read.
fn messages(mut proto: &[u8], number: u64) -> Vec<&[u8]> {
   let mut found = Vec::new();
   let mut next = || -> Option<(u64, Option<&[u8]>)> {
      let key = varint(&mut proto)?;
      let len = match key & 7 {
         0 => {
            varint(&mut proto)?;
            return Some((key >> 3, None));
         },
         1 => 8,
         2 => usize::try_from(varint(&mut proto)?).ok()?,
         5 => 4,
         _ => return None,
      };
      let (bytes, rest) = proto.split_at_checked(len)?;
      proto = rest;
      Some((key >> 3, (key & 7 == 2).then_some(bytes)))
   };
   while let Some((at, bytes)) = next() {
      if at == number {
         found.extend(bytes);
      }
   }
   found
}

/// The servers in the order of the server list, from the account's
/// `guild_folders` setting: folders of packed ids.
fn listed_order(settings: &[u8]) -> Vec<u64> {
   messages(settings, 14)
      .into_iter()
      .flat_map(|folders| messages(folders, 1))
      .flat_map(|folder| messages(folder, 1))
      .flat_map(|ids| ids.chunks_exact(8))
      .filter_map(|id| Some(u64::from_le_bytes(id.try_into().ok()?)))
      .collect()
}

/// What the client has saved: the servers' order, and each one's slots.
async fn saved() -> (Vec<u64>, HashMap<u64, (i64, u32)>) {
   let order = sql(
      "SELECT v FROM user_settings_proto WHERE k = 'settings.preloaded' LIMIT 1".to_owned(),
      Vec::new(),
   )
   .await
   .ok()
   .and_then(|found| {
      match found.rows.first()?.first()? {
         Stored::Blob(settings) => Some(listed_order(settings)),
         _ => None,
      }
   })
   .unwrap_or_default();
   let boosts = sql(
      "SELECT k, json_extract(CAST(v AS TEXT), '$.properties.premium_tier'), \
       coalesce(json_extract(CAST(v AS TEXT), '$.premium_features.additional_sound_slots'), \
       json_extract(CAST(v AS TEXT), '$.properties.premium_features.additional_sound_slots')) \
       FROM guilds"
         .to_owned(),
      Vec::new(),
   )
   .await
   .map(|found| {
      found
         .rows
         .iter()
         .filter_map(|row| {
            let Stored::Text(key) = row.first()? else {
               return None;
            };
            let id = key.trim_start_matches('0').parse().ok()?;
            let &Stored::Integer(tier) = row.get(1)? else {
               return None;
            };
            let extra = match row.get(2) {
               Some(&Stored::Integer(extra)) => u32::try_from(extra).unwrap_or(0),
               _ => 0,
            };
            Some((id, (tier, extra)))
         })
         .collect()
   })
   .unwrap_or_default();
   (order, boosts)
}

fn guild(json: &Json, boosts: &HashMap<u64, (i64, u32)>) -> Option<Guild> {
   let id = json.get("id")?.unsigned()?;
   let permissions = json
      .get("permissions")
      .and_then(|permissions| permissions.unsigned())
      .unwrap_or(0);
   let raised = has_feature(json, "MORE_SOUNDBOARD") == Some(true);
   Some(Guild {
      id,
      name: json
         .get("name")
         .and_then(|name| name.text())
         .unwrap_or_else(|| id.to_string()),
      icon: json
         .get("icon")
         .and_then(|icon| icon.text())
         .filter(|icon| !icon.is_empty()),
      allowed: json.get("owner").and_then(|owner| owner.boolean()) == Some(true)
         || permissions & (PERM_ADMINISTRATOR | PERM_CREATE_GUILD_EXPRESSIONS) != 0,
      slots: boosts
         .get(&id)
         .map(|&(tier, extra)| slots(tier, raised, NEW_GUILD_SOUND_SLOTS.saturating_add(extra))),
      raised,
      sounding: has_feature(json, "SOUNDBOARD") != Some(false),
   })
}

/// Starts following the servers' sounds. Where the client can't tell of a
/// change, they load anew every time.
pub fn follow() {
   if LIBRARY.with_borrow(|library| !library.hooks.is_empty()) {
      return;
   }
   let all = Filter {
      channel: None,
      guild:   None,
      author:  None,
   };
   let events = CHANGES
      .into_iter()
      .map(|event| (LISTEN_SOUNDS, event))
      .chain([(LISTEN_READY, "READY")]);
   let mut hooks = Vec::with_capacity(CHANGES.len() + 1);
   let mut live = true;
   for (tag, event) in events {
      match subscribe(tag, event, all) {
         Ok(hook) => hooks.push(hook),
         Err(err) => {
            live = false;
            write(Level::Info, &format!("no {event}: {}", err.name()));
         },
      }
   }
   LIBRARY.with_borrow_mut(|library| {
      library.hooks = hooks;
      library.live = live;
   });
}

/// Takes in the change `payload` tells of. A new session tells of none, though
/// there may have been some.
pub fn changed(tag: u32, payload: &Payload) {
   let Some(id) = payload.guild().filter(|_| tag == LISTEN_SOUNDS) else {
      LIBRARY.with_borrow_mut(Library::distrust);
      return;
   };
   let event = payload.event();
   let json = payload.json();
   LIBRARY.with_borrow_mut(|library| {
      if let Some(guild) = library.guilds.iter_mut().find(|guild| guild.id == id) {
         guild.sounding = true;
      }
      // An answer on its way may be from before the change.
      if library.loading.contains(&id) {
         library.stale.insert(id);
      }
      let Some(sounds) = library.sounds.get_mut(&id) else {
         return;
      };
      let known = match event.as_str() {
         "GUILD_SOUNDBOARD_SOUND_CREATE" | "GUILD_SOUNDBOARD_SOUND_UPDATE" => {
            sound_item(&json, id).map(|item| keep(sounds, item))
         },
         "GUILD_SOUNDBOARD_SOUND_DELETE" => {
            json
               .get("sound_id")
               .and_then(|sound| sound.unsigned())
               .map(|gone| sounds.retain(|sound| sound.id != gone))
         },
         _ => None,
      };
      if known.is_none() {
         library.stale.insert(id);
      }
   });
}

fn keep(sounds: &mut Vec<Item>, item: Item) {
   match sounds.iter_mut().find(|sound| sound.id == item.id) {
      Some(sound) => *sound = item,
      None => sounds.push(item),
   }
}

pub fn forget() {
   LIBRARY.with_borrow_mut(|library| {
      library.guilds.clear();
      library.sounds.clear();
      library.stale.clear();
   });
}

/// Loads the sounds of server `id`, or Discord's own.
pub async fn load_sounds(id: u64) -> Result<Vec<Item>, String> {
   let path = if id == DEFAULTS_SOURCE {
      "/soundboard-default-sounds".to_owned()
   } else {
      format!("/guilds/{id}/soundboard-sounds")
   };
   LIBRARY.with_borrow_mut(|library| {
      library.loading.insert(id);
      library.stale.remove(&id);
   });
   let loaded = api(Verb::Get, &path, None, false)
      .await
      .map(|sounds| sound_list(&sounds, id))
      .map_err(|err| err.message);
   LIBRARY.with_borrow_mut(|library| {
      library.loading.remove(&id);
      if let Ok(items) = &loaded {
         library.sounds.insert(id, items.clone());
      } else if library.sounds.contains_key(&id) {
         library.stale.insert(id);
      }
   });
   window::show_room();
   loaded
}

#[derive(Clone, Copy)]
enum Missing {
   Sounds(u64),
   Slots(u64),
}

async fn fill(missing: Missing) {
   // Another load may have brought it since.
   let known = LIBRARY.with_borrow(|library| {
      match missing {
         Missing::Sounds(id) => !library.lacks(id),
         Missing::Slots(id) => {
            library
               .guilds
               .iter()
               .any(|guild| guild.id == id && guild.slots.is_some())
         },
      }
   });
   if known {
      return;
   }
   match missing {
      Missing::Sounds(id) => {
         if let Err(err) = load_sounds(id).await {
            write(
               Level::Warn,
               &format!("couldn't load the sounds of {id}: {err}"),
            );
         }
      },
      Missing::Slots(id) => {
         match api(Verb::Get, &format!("/guilds/{id}"), None, false).await {
            Ok(answer) => {
               LIBRARY.with_borrow_mut(|library| {
                  if let Some(guild) = library.guilds.iter_mut().find(|guild| guild.id == id) {
                     guild.slots = Some(slots_for(&answer));
                  }
               });
               window::show_room();
            },
            Err(err) => {
               write(
                  Level::Warn,
                  &format!("couldn't read the slots of {id}: {}", err.message),
               );
            },
         }
      },
   }
}

/// Loads the servers, without their sounds.
pub async fn list() {
   let (listed, (order, boosts)) = both(
      api(Verb::Get, "/users/@me/guilds?limit=200", None, false),
      saved(),
   )
   .await;
   LIBRARY.with_borrow_mut(|library| {
      match listed {
         Ok(listed) => {
            let places = order
               .iter()
               .enumerate()
               .map(|(at, id)| (*id, at))
               .collect::<HashMap<_, _>>();
            let mut guilds = listed
               .items()
               .iter()
               .filter_map(|json| guild(json, &boosts))
               .collect::<Vec<_>>();
            guilds.sort_by_key(|guild| places.get(&guild.id).copied().unwrap_or(usize::MAX));
            library.guilds = guilds;
         },
         Err(err) => {
            write(
               Level::Warn,
               &format!("couldn't list the servers: {}", err.message),
            );
         },
      }
   });
}

/// Loads the servers and every sound not known yet, `focus`'s first and
/// whatever its features say.
pub async fn load(focus: Option<u64>) {
   follow();
   list().await;
   load_missing(focus).await;
}

/// Loads what is not known yet, without asking for the servers again. False
/// when there was nothing to load.
pub async fn catch_up(focus: Option<u64>) -> bool {
   follow();
   if LIBRARY.with_borrow(|library| library.guilds.is_empty()) {
      list().await;
   }
   load_missing(focus).await
}

async fn load_missing(focus: Option<u64>) -> bool {
   let missing = LIBRARY.with_borrow_mut(|library| {
      if !library.live {
         library.distrust();
      }
      let mut sounds = library
         .guilds
         .iter()
         .filter(|guild| guild.sounding || focus == Some(guild.id))
         .map(|guild| guild.id)
         .chain([DEFAULTS_SOURCE])
         .filter(|&id| library.lacks(id))
         .collect::<Vec<_>>();
      sounds.sort_by_key(|&id| focus != Some(id));
      sounds
         .into_iter()
         .map(Missing::Sounds)
         .chain(unknown_slots(library))
         .collect::<Vec<_>>()
   });
   let any = !missing.is_empty();
   all_of(AT_ONCE, missing.into_iter().map(fill)).await;
   any
}

fn unknown_slots(library: &Library) -> impl Iterator<Item = Missing> {
   library
      .guilds
      .iter()
      .filter(|guild| guild.allowed && guild.slots.is_none())
      .map(|guild| Missing::Slots(guild.id))
}

/// Loads what [`candidates`] lacks to count right.
pub async fn load_room() {
   let missing = LIBRARY.with_borrow(|library| {
      library
         .guilds
         .iter()
         .filter(|guild| guild.allowed && guild.sounding)
         .map(|guild| guild.id)
         .filter(|id| library.lacks(*id) && !library.loading.contains(id))
         .map(Missing::Sounds)
         .chain(unknown_slots(library))
         .collect::<Vec<_>>()
   });
   all_of(AT_ONCE, missing.into_iter().map(fill)).await;
}

/// The servers that have sounds, Discord's own last.
pub fn groups() -> Vec<Group> {
   LIBRARY.with_borrow(|library| {
      let sounds = |id: &u64| library.sounds.get(id).filter(|sounds| !sounds.is_empty());
      let mut groups = library
         .guilds
         .iter()
         .filter_map(|guild| {
            Some(Group {
               id:     guild.id,
               name:   guild.name.clone(),
               icon:   guild.icon.clone(),
               sounds: sounds(&guild.id)?.clone(),
            })
         })
         .collect::<Vec<_>>();
      if let Some(sounds) = sounds(&DEFAULTS_SOURCE) {
         groups.push(Group {
            id:     DEFAULTS_SOURCE,
            name:   DEFAULTS_TITLE.to_owned(),
            icon:   None,
            sounds: sounds.clone(),
         });
      }
      groups
   })
}

/// The servers the account may add sounds to, with how many each has.
pub fn candidates() -> Vec<(Guild, u32)> {
   LIBRARY.with_borrow(|library| {
      library
         .guilds
         .iter()
         .filter(|guild| guild.allowed)
         .map(|guild| {
            let used = library.sounds.get(&guild.id).map_or(0, Vec::len);
            (guild.clone(), u32::try_from(used).unwrap_or(u32::MAX))
         })
         .collect()
   })
}

pub fn find(id: u64) -> Option<Guild> {
   LIBRARY.with_borrow(|library| library.guilds.iter().find(|guild| guild.id == id).cloned())
}

/// Whether server `id` is known to have no sounds.
pub fn soundless(id: u64) -> bool {
   LIBRARY.with_borrow(|library| {
      library.sounds.get(&id).map_or_else(
         || {
            library
               .guilds
               .iter()
               .any(|guild| guild.id == id && !guild.sounding)
         },
         |sounds| sounds.is_empty() && !library.stale.contains(&id),
      )
   })
}

/// The cloner made server `id`.
pub fn created(id: u64, name: &str) {
   LIBRARY.with_borrow_mut(|library| {
      library.sounds.insert(id, Vec::new());
      library.guilds.push(Guild {
         id,
         name: name.to_owned(),
         icon: None,
         allowed: true,
         slots: Some(NEW_GUILD_SOUND_SLOTS),
         raised: false,
         sounding: true,
      });
   });
}

/// The cloner copied `item` to the server it names as its source.
pub fn copied(item: Item) {
   LIBRARY.with_borrow_mut(|library| {
      if let Some(guild) = library
         .guilds
         .iter_mut()
         .find(|guild| guild.id == item.source)
      {
         guild.sounding = true;
      }
      // Discord's own word of it may have come first.
      if let Some(sounds) = library.sounds.get_mut(&item.source)
         && sounds.iter().all(|sound| sound.id != item.id)
      {
         sounds.push(item);
      }
   });
}
