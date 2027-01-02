use std::{
   cell::RefCell,
   collections::{
      BTreeMap,
      HashSet,
   },
};

use sunbird::plugin::{
   discord::{
      Method,
      Request as DiscordRequest,
      Response,
      Route,
   },
   discord_write::intercept_responses,
   entities::Body,
   host::{
      current_user,
      defer,
      sleep,
   },
   http::{
      Method as HttpMethod,
      Request as HttpRequest,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Choice,
      Field,
      FieldKind,
      Kind,
      Multiselect,
      Spec,
      SwitchSpec,
      define,
      define_page,
      get_list,
      set_list,
   },
   storage,
   surfaces::call,
   ui::{
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   PluginStoreOp,
   Surface,
};

const API_URL: &str = "apiUrl";
/// The client mods whose badges show.
const MODS: &str = "showClientMods";
/// Pressed by the Toolbox too, as Equicord's row there.
const REFETCH: &str = "refetch";
const JOIN: &str = "join";
const INVITE: &str = "https://discord.gg/kwHCJPxp8t";

/// The switch that hid BadgeVault's badges before there was one list of mods,
/// and the note that it has been read.
const OLD_BADGE_VAULT: &str = "badgeVault";
const OLD_READ: &str = "old-settings-read";

const API: &str = "https://badges.equicord.org/";
const REFRESH_MS: u32 = 30 * 60 * 1000;
const BADGE_ID_BASE: u64 = 900_000;
const CACHE_KEY: &str = "equibadges";

const ART_OVERRIDES: [(&str, &str); 1] = [(
   "vencord:vencord contributor",
   "https://cdn.discordapp.com/emojis/1562267648857997356.webp?size=128",
)];

const ART_HOSTS: [&str; 8] = [
   "*.equicord.org",
   "badges.vencord.dev",
   "gb.obamabot.me",
   "nekocord.dev",
   "codeberg.org",
   "paicord.llsc12.me",
   "raw.githubusercontent.com",
   "i.imgur.com",
];

type Provider = (&'static str, &'static str, Option<(&'static str, &'static str)>);

/// Each mod with its name on a badge, and where it can be picked its value and
/// name in the setting. Vencord's and Equicord's always show: Equicord's own
/// badge plugin, which can't be turned off, draws those.
const PROVIDERS: [Provider; 18] = [
   (
      "badgevault",
      "BadgeVault",
      Some(("showCustom", "BadgeVault")),
   ),
   ("nekocord", "Nekocord", Some(("showNekocord", "Nekocord"))),
   ("reviewdb", "ReviewDB", Some(("showReviewDB", "ReviewDB"))),
   ("aero", "Aero", Some(("showAero", "Aero"))),
   ("aliucord", "Aliucord", Some(("showAliucord", "Aliucord"))),
   ("raincord", "Raincord", Some(("showRaincord", "Raincord"))),
   ("velocity", "Velocity", Some(("showVelocity", "Velocity"))),
   ("enmity", "Enmity", Some(("showEnmity", "Enmity"))),
   ("paicord", "Paicord", Some(("showPaicord", "Paicord"))),
   ("bunny", "Bunny", Some(("showBunny", "Bunny"))),
   ("goosemod", "GooseMod", Some(("showGooseMod", "GooseMod"))),
   (
      "replugged",
      "Replugged",
      Some(("showReplugged", "Replugged")),
   ),
   (
      "betterdiscord",
      "BetterDiscord",
      Some(("showBetterDiscord", "BetterDiscord")),
   ),
   (
      "vendroidenhanced",
      "VendroidEnhanced",
      Some(("showVendroidEnhanced", "Vendroid Enhanced")),
   ),
   ("revenge", "Revenge", Some(("showRevenge", "Revenge"))),
   ("record", "ReCord", Some(("showReCord", "ReCord"))),
   ("vencord", "Vencord", None),
   ("equicord", "Equicord", None),
];

#[derive(Clone, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct BadgeEntry {
   #[json(rename = "mod", skip_if_none)]
   mod_name: Option<String>,
   #[json(skip_if_none)]
   badge:    Option<String>,
   #[json(skip_if_none)]
   tooltip:  Option<String>,
   #[json(skip_if_none)]
   rarity:   Option<u32>,
}

#[derive(Clone)]
struct Badge {
   uri:    String,
   name:   String,
   source: String,
   rarity: u32,
}

/// Equicord's rarity for a badge that names none.
const COMMON: u32 = 1;

impl Badge {
   fn id(&self) -> u64 {
      let mut hash: u32 = 2166136261;
      for ch in self.uri.chars() {
         hash ^= ch as u32;
         hash = hash.wrapping_mul(16777619);
      }
      BADGE_ID_BASE + u64::from(hash % 1_000_000_000)
   }

   fn animated(&self) -> bool {
      let lower = self.uri.to_ascii_lowercase();
      let bytes = lower.as_bytes();
      for (i, _) in lower.match_indices(".gif") {
         let after = i + 4;
         if after >= bytes.len() || matches!(bytes[after], b'?' | b'#') {
            return true;
         }
      }
      for (i, _) in lower.match_indices(".webp") {
         let after = i + 5;
         if after >= bytes.len() || matches!(bytes[after], b'?' | b'#') {
            return true;
         }
      }
      false
   }

   fn url(&self, animated: bool) -> String {
      format!(
         "https://cdn.discordapp.com/badge-icons/phx_u_{}{}",
         to_hex(&self.uri),
         if animated { ".gif" } else { ".png" }
      )
   }
}

/// The host of an `https` address, in lowercase.
fn host_of(uri: &str) -> Option<String> {
   let lower = uri.to_ascii_lowercase();
   let rest = lower.strip_prefix("https://")?;
   let end = rest.find(['/', ':', '?', '#']).unwrap_or(rest.len());
   Some(rest[..end].to_owned()).filter(|host| !host.is_empty())
}

/// Whether art comes from a host known for badges, or from the API's own.
fn allowed_art(uri: &str, api: Option<&str>) -> bool {
   let Some(host) = host_of(uri) else {
      return false;
   };
   host == "cdn.discordapp.com"
      || api == Some(host.as_str())
      || ART_HOSTS.iter().any(|allowed| {
         if allowed.starts_with("*.") {
            host.ends_with(&allowed[1..])
         } else {
            host == **allowed
         }
      })
}

fn to_hex(text: &str) -> String {
   let mut out = String::with_capacity(text.len() * 2);
   for ch in text.chars() {
      out.push_str(&format!("{:02x}", ch as u32));
   }
   out
}

fn parse_badges(entries: &[BadgeEntry], shown: Option<&[String]>, api: Option<&str>) -> Vec<Badge> {
   let mut badges = Vec::new();
   let mut seen = HashSet::new();
   for entry in entries {
      let Some(mod_raw) = entry.mod_name.as_deref() else {
         continue;
      };
      let mod_name = mod_raw.trim().to_ascii_lowercase();
      if mod_name.is_empty() || mod_name == "discord" {
         continue;
      }
      let provider = PROVIDERS.iter().find(|(key, ..)| *key == mod_name);
      if let Some((.., Some((value, _)))) = provider
         && shown.is_some_and(|shown| !shown.iter().any(|picked| picked == value))
      {
         continue;
      }
      let Some(tooltip_raw) = entry.tooltip.as_deref() else {
         continue;
      };
      let name = tooltip_raw.trim().to_owned();
      let uri = ART_OVERRIDES
         .iter()
         .find(|(key, _)| *key == format!("{mod_name}:{}", name.to_ascii_lowercase()))
         .map(|(_, uri)| (*uri).to_owned())
         .unwrap_or_else(|| entry.badge.as_deref().unwrap_or("").trim().to_owned());
      if name.is_empty() || !allowed_art(&uri, api) || !seen.insert(uri.clone()) {
         continue;
      }
      let source = provider.map_or_else(|| mod_name.clone(), |(_, name, _)| (*name).to_owned());
      badges.push(Badge {
         uri,
         name,
         source,
         rarity: entry.rarity.unwrap_or(COMMON),
      });
   }
   badges
}

#[derive(sunbird_sdk::ToJson)]
struct ProfileBadge {
   id:              String,
   description:     String,
   icon:            String,
   simple_icon_url: String,
   /// The client mod it came from, for plugins that filter badges. Discord
   /// skips the field.
   mod_source:      String,
}

#[derive(sunbird_sdk::ToJson)]
struct BadgesEntry {
   badge_id:                  u64,
   name:                      String,
   description:               String,
   rarity:                    u32,
   simple_icon_url:           String,
   simple_icon_raster_url:    String,
   complex_icon_static_url:   String,
   is_earnable:               bool,
   owned:                     bool,
   hidden:                    bool,
   mod_source:                String,
   info_label:                String,
   #[json(skip_if_none)]
   complex_icon_animated_url: Option<String>,
}

/// Builds the `badges` array, injected first, then whatever `data` already has.
fn injected_badges(data: &mut Value, injected: Vec<String>) -> String {
   let mut items = injected;
   if let Some(existing) = data.get("badges") {
      items.extend(existing.items().into_iter().map(|item| item.to_text()));
   }
   let array = format!("[{}]", items.join(","));
   let _ = data.set("badges", &array);
   data.to_text()
}

#[derive(sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Cache {
   users: BTreeMap<String, Vec<BadgeEntry>>,
}

#[derive(sunbird_sdk::FromJson)]
struct ApiResponse {
   users: BTreeMap<String, Vec<BadgeEntry>>,
}

struct State {
   users: BTreeMap<String, Vec<BadgeEntry>>,
   hooks: Option<(Interceptor, Interceptor)>,
}

type Interceptor = sunbird::plugin::discord::Interceptor;

thread_local! {
   static STATE: RefCell<State> = const { RefCell::new(State {
      users: BTreeMap::new(),
      hooks: None,
   }) };
}

fn read_cache() {
   let Some(json) = storage::get(CACHE_KEY) else {
      return;
   };
   let Some(cached) = Cache::parse(&json) else {
      return;
   };
   if cached.users.is_empty() {
      return;
   }
   STATE.with_borrow_mut(|state| state.users = cached.users);
}

/// The address picked, or Equicord's while there is none.
fn api_url() -> String {
   match settings::get(API_URL) {
      settings::Value::Text(url) if !url.trim().is_empty() => url.trim().to_owned(),
      _ => API.to_owned(),
   }
}

/// Fetches the badges. False when that failed, which leaves the old ones.
async fn refresh_users() -> bool {
   let url = api_url();
   let response = sunbird::plugin::http::fetch(HttpRequest {
      method:  HttpMethod::Get,
      url:     format!("{}/users", url.strip_suffix('/').unwrap_or(&url)),
      headers: vec![],
      body:    None,
   })
   .await;
   let Ok(response) = response else {
      return false;
   };
   if response.status != 200 {
      return false;
   }
   let body = String::from_utf8_lossy(&response.body);
   let Some(body) = ApiResponse::parse(&body).filter(|body| !body.users.is_empty()) else {
      return false;
   };
   let cache = Cache { users: body.users };
   if let Err(err) = storage::set(CACHE_KEY, &cache.to_json()) {
      write(
         Level::Warn,
         &format!("saving the badge cache: {}", err.name()),
      );
   }
   STATE.with_borrow_mut(|state| state.users = cache.users);
   true
}

fn field(key: &str, title: &str, description: &str, kind: FieldKind) -> Field {
   Field {
      key: key.to_owned(),
      title: title.to_owned(),
      description: (!description.is_empty()).then(|| description.to_owned()),
      kind,
   }
}

fn define_settings() {
   let mods = PROVIDERS
      .iter()
      .filter_map(|(.., picked)| *picked)
      .map(|(value, label)| {
         Choice {
            value: value.to_owned(),
            label: label.to_owned(),
         }
      })
      .collect::<Vec<_>>();
   define_page(&[
      field(
         JOIN,
         "Join GlobalBadges Server",
         "",
         FieldKind::Basic(Kind::Button(None)),
      ),
      field(
         API_URL,
         "Api Url",
         "API to use",
         FieldKind::Basic(Kind::Text(API.to_owned())),
      ),
      field(
         MODS,
         "Specific Client Mods",
         "",
         FieldKind::Multiselect(Multiselect {
            default: mods.iter().map(|choice| choice.value.clone()).collect(),
            options: mods,
         }),
      ),
      field(
         REFETCH,
         "Refetch Global Badges",
         "",
         FieldKind::Basic(Kind::Button(None)),
      ),
   ]);
}

/// Defines the settings, taking BadgeVault out of the mods once for someone
/// who had switched its badges off.
fn load_settings() {
   if storage::get(OLD_READ).is_some() {
      define_settings();
      return;
   }
   // Only a saved choice reads as off here.
   define(&[Spec {
      key:         OLD_BADGE_VAULT.to_owned(),
      title:       "BadgeVault badges".to_owned(),
      description: None,
      kind:        Kind::Switch(SwitchSpec {
         default: true,
         holds:   None,
      }),
   }]);
   let off = matches!(
      settings::get(OLD_BADGE_VAULT),
      settings::Value::Switch(false)
   );
   define_settings();
   if off && let Some(mut shown) = get_list(MODS) {
      shown.retain(|value| value != "showCustom");
      set_list(MODS, &shown);
   }
   let _ = storage::set(OLD_READ, "true");
}

/// Whether an entry is from Vencord's or Equicord's donor list, which also has
/// Equicord's translators. Contributors are on neither.
fn from_donor_list(entry: &BadgeEntry) -> bool {
   let text = |field: &Option<String>| field.as_deref().unwrap_or("").trim().to_ascii_lowercase();
   matches!(text(&entry.mod_name).as_str(), "vencord" | "equicord")
      && !text(&entry.tooltip).contains("contributor")
}

/// Whether HideClientBadges is on and wants the donor lists left out.
fn donors_blocked() -> bool {
   call(
      Surface::PluginStore.name(),
      PluginStoreOp::Shared.name(),
      "{\"plugin\":\"hide-client-badges\",\"key\":\"blockDonorLists\"}",
   )
   .ok()
   .and_then(|answer| Value::parse(&answer))
   .is_some_and(|answer| {
      ["enabled", "value"]
         .iter()
         .all(|key| answer.get(key).and_then(|on| on.boolean()) == Some(true))
   })
}

fn badges_for(user_id: &str) -> Vec<Badge> {
   let shown = get_list(MODS);
   let api = host_of(&api_url());
   STATE.with_borrow(|state| {
      let Some(entries) = state.users.get(user_id) else {
         return vec![];
      };
      if entries.iter().any(from_donor_list) && donors_blocked() {
         let entries = entries
            .iter()
            .filter(|entry| !from_donor_list(entry))
            .cloned()
            .collect::<Vec<_>>();
         return parse_badges(&entries, shown.as_deref(), api.as_deref());
      }
      parse_badges(entries, shown.as_deref(), api.as_deref())
   })
}

enum UserRoute {
   Profile { id: String },
   Badges { id: String },
}

impl UserRoute {
   fn parse(path: &str) -> Option<Self> {
      let rest = path.strip_prefix("/users/")?;
      let (id, tail) = rest.split_once('/')?;
      let kind =
         if tail == "profile" || tail.starts_with("profile?") || tail.starts_with("profile#") {
            0
         } else if tail == "badges" || tail.starts_with("badges?") || tail.starts_with("badges#") {
            1
         } else {
            return None;
         };
      if id == "@me" {
         if kind == 1 {
            return None;
         }
         let id = current_user()?.to_string();
         return Some(Self::Profile { id });
      }
      if !id.chars().all(|ch| ch.is_ascii_digit()) {
         return None;
      }
      Some(if kind == 0 {
         Self::Profile { id: id.to_owned() }
      } else {
         Self::Badges { id: id.to_owned() }
      })
   }
}

struct GlobalBadges;

#[sunbird_sdk::plugin(
   grants: [discord_write, http, surfaces],
   description: "Adds global badges from other client mods",
   version: "0.6.1",
   min_sunbird: "2027.01.02.0130",
   author: "iFlex0x, wolfieeeeeeee",
   warning: "Fetches badges from Equibadges (badges.equicord.org)",
)]
impl Plugin for GlobalBadges {
   async fn setting_pressed(key: String) {
      match key.as_str() {
         REFETCH => {
            toast(if refresh_users().await {
               "Successfully refetched global badges!"
            } else {
               "Couldn't refetch the badges"
            });
         },
         JOIN if open_url(INVITE).is_err() => toast("Couldn't open the invite"),
         _ => {},
      }
   }

   async fn init() -> Result<(), String> {
      load_settings();
      read_cache();
      let profile = intercept_responses(0, &Route {
         method:   Some(Method::Get),
         endpoint: Api::Profile.into(),
      });
      let badges = intercept_responses(0, &Route {
         method:   Some(Method::Get),
         endpoint: Api::Badges.into(),
      });
      STATE.with_borrow_mut(|state| state.hooks = Some((profile, badges)));
      refresh_users().await;
      defer(0, 0);
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      loop {
         sleep(REFRESH_MS).await;
         refresh_users().await;
      }
   }

   async fn discord_rewrite_response(
      _tag: u32,
      request: DiscordRequest,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      let path = request.path.as_str();
      let route = UserRoute::parse(path)?;
      let text = body.text()?;
      match route {
         UserRoute::Profile { id } => {
            if !(200..300).contains(&status) {
               return None;
            }
            let mut data = Value::parse(&text)?;
            if data.kind() != sunbird::plugin::json::Kind::Object {
               return None;
            }
            let extra = badges_for(&id);
            if extra.is_empty() {
               return None;
            }
            let injected = extra
               .iter()
               .map(|badge| {
                  ProfileBadge {
                     id:              badge.id().to_string(),
                     description:     badge.name.clone(),
                     icon:            format!("phx_u_{}", to_hex(&badge.uri)),
                     simple_icon_url: badge.uri.clone(),
                     mod_source:      badge.source.clone(),
                  }
                  .to_json()
               })
               .collect::<Vec<_>>();
            Some(Response {
               status,
               body: injected_badges(&mut data, injected),
            })
         },
         UserRoute::Badges { id } => {
            let no_badges = status == 404;
            if !no_badges && !(200..300).contains(&status) {
               return None;
            }
            let extra = badges_for(&id);
            if extra.is_empty() {
               return None;
            }
            let mut data = if no_badges {
               Value::parse("{}")?
            } else {
               let data = Value::parse(&text)?;
               if data.kind() != sunbird::plugin::json::Kind::Object {
                  return None;
               }
               data
            };
            let injected = extra
               .iter()
               .map(|badge| {
                  BadgesEntry {
                     badge_id:                  badge.id(),
                     name:                      badge.name.clone(),
                     description:               badge.name.clone(),
                     rarity:                    badge.rarity,
                     simple_icon_url:           badge.url(false),
                     simple_icon_raster_url:    badge.url(false),
                     complex_icon_static_url:   badge.url(false),
                     is_earnable:               true,
                     owned:                     true,
                     hidden:                    false,
                     mod_source:                badge.source.clone(),
                     info_label:                badge.source.clone(),
                     complex_icon_animated_url: badge.animated().then(|| badge.url(true)),
                  }
                  .to_json()
               })
               .collect::<Vec<_>>();
            Some(Response {
               status: if no_badges { 200 } else { status },
               body:   injected_badges(&mut data, injected),
            })
         },
      }
   }
}
