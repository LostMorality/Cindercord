use std::cell::RefCell;

use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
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
   json::{
      Kind,
      Value,
   },
   surfaces::call,
};
use sunbird_sdk::{
   Api,
   PluginStoreOp,
   SettingsPagesOp,
   Surface,
};

/// Badge art other plugins point Discord at goes through this path, so a badge using it is a
/// client mod badge rather than one of Discord's.
const MOD_ICON: &str = "phx_u_";
const MOD_ICON_URL: &str = "/badge-icons/phx_u_";
/// How often the hooks move behind the other plugins' badge hooks.
const REORDER_MS: u32 = 60_000;
const FIRST_REORDER_MS: u32 = 500;
/// How long the hooks from before a move stay at least. A response runs only the hooks that were there when
/// its request went out, so dropping them at once would let one on its way through unfiltered.
const OVERLAP_MS: u32 = 10_000;

/// Discord's badge window ids for its Nitro and server boost badges.
const NITRO_BOOST_IDS: [u64; 2] = [1, 12];

/// The switches of each kind count for nothing while every badge is hidden.
const FIELDS: &str = r#"{"fields":{"hideVencord":{"off_while":{"key":"hideAll","is":true}},"hideEquicord":{"off_while":{"key":"hideAll","is":true}},"hideOtherMods":{"off_while":{"key":"hideAll","is":true}},"hidePlugins":{"off_while":{"key":"hideAll","is":true}}}}"#;

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   Profile,
   Badges,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "hideAll",
      title = "Hide All",
      description = "Hide every client mod badge. Turn this off to pick which kinds to hide below.",
      default = true
   )]
   hide_mods:         bool,
   #[setting(
      key = "hideVencord",
      title = "Hide Vencord",
      description = "Hide Vencord donor, custom and contributor badges.",
      default = true
   )]
   hide_vencord:      bool,
   #[setting(
      key = "hideEquicord",
      title = "Hide Equicord",
      description = "Hide Equicord donor, custom, translator and contributor badges.",
      default = true
   )]
   hide_equicord:     bool,
   #[setting(
      key = "hideOtherMods",
      title = "Hide Other Mods",
      description = "Hide other mods' badges from GlobalBadges (Aliucord, BetterDiscord, \
                     Replugged, Nekocord, ReviewDB and more).",
      default = true
   )]
   hide_other_mods:   bool,
   #[setting(
      key = "hidePlugins",
      title = "Hide Plugins",
      description = "Hide badges that plugins add, like FriendshipRanks.",
      default = true
   )]
   hide_plugins:      bool,
   #[setting(
      key = "keepOwn",
      title = "Keep Own",
      description = "Leave your own profile alone, so you still see all of your own badges.",
      default = false
   )]
   keep_own:          bool,
   #[setting(
      key = "keepContributors",
      title = "Keep Contributors",
      description = "Keep Vencord and Equicord contributor and translator badges.",
      default = false
   )]
   keep_contributors: bool,
   #[setting(
      key = "blockDonorLists",
      title = "Block Donor Lists",
      description = "Leave the Vencord and Equicord donor badge lists out of GlobalBadges. They \
                     come in one download with every other mod's badges here, so this saves none.",
      default = false
   )]
   block_donors:      bool,
   #[setting(
      key = "hideNitroBoost",
      title = "Hide Nitro Boost",
      description = "Also hide Discord's own Nitro and server boost badges, in profiles and in \
                     other people's badge window.",
      default = false
   )]
   hide_nitro_boost:  bool,
}

thread_local! {
   static HOOKS: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
}

/// Registers the hooks anew and returns the ones they replace. Response hooks run in the order they
/// were made, so making them again puts them after any badge-adding hook another plugin made since.
fn hook() -> Vec<Interceptor> {
   HOOKS.replace(vec![
      intercept_responses(Hook::Profile.into(), &Route {
         method:   Some(Method::Get),
         endpoint: Api::Profile.into(),
      }),
      intercept_responses(Hook::Badges.into(), &Route {
         method:   Some(Method::Get),
         endpoint: Api::Badges.into(),
      }),
   ])
}

/// The user id in `/users/{id}/...`, with `@me` as the signed-in user.
fn user_of(path: &str) -> Option<u64> {
   let rest = path.strip_prefix("/users/")?;
   let id = rest.split(['/', '?', '#']).next()?;
   if id == "@me" {
      return current_user();
   }
   id.parse().ok()
}

fn is_own(path: &str) -> bool {
   match (user_of(path), current_user()) {
      (Some(user), Some(me)) => user == me,
      _ => path.starts_with("/users/@me/"),
   }
}

fn text_of(value: &Value, key: &str) -> String {
   value.get(key).and_then(|field| field.text()).unwrap_or_default()
}

fn contributor(name: &str) -> bool {
   let lower = name.to_ascii_lowercase();
   lower.contains("contributor") || lower.contains("translator")
}

fn nitro_or_boost(id: &str) -> bool {
   id.starts_with("premium") || id.starts_with("guild_booster")
}

/// Whether the switch for a mod badge's kind hides it. `source` is the client
/// mod GlobalBadges names, and a badge without one was added by some other
/// plugin.
fn hides(options: &Options, source: &str) -> bool {
   if options.hide_mods {
      return true;
   }
   match source.to_ascii_lowercase().as_str() {
      "" => options.hide_plugins,
      "vencord" => options.hide_vencord,
      "equicord" => options.hide_equicord,
      _ => options.hide_other_mods,
   }
}

/// Whether a mod badge stays. Only Vencord's and Equicord's own contributor
/// badges are kept back, as other mods' badges can carry any text.
fn keep_mod(options: &Options, badge: &Value, name: &str) -> bool {
   let source = text_of(badge, "mod_source");
   let own = source.eq_ignore_ascii_case("vencord") || source.eq_ignore_ascii_case("equicord");
   (options.keep_contributors && own && contributor(name)) || !hides(options, &source)
}

fn keep_profile_badge(options: &Options, badge: &Value) -> bool {
   let icon = text_of(badge, "icon");
   let url = text_of(badge, "simple_icon_url");
   let is_mod = icon.starts_with(MOD_ICON) || url.contains(MOD_ICON_URL);
   if is_mod {
      return keep_mod(options, badge, &text_of(badge, "description"));
   }
   !(options.hide_nitro_boost && nitro_or_boost(&text_of(badge, "id")))
}

/// `own` is the user's own catalog, which keeps Discord's badges, as it's also
/// where they are customized.
fn keep_directory_badge(options: &Options, badge: &Value, own: bool) -> bool {
   let is_mod = ["simple_icon_url", "simple_icon_raster_url", "complex_icon_static_url"]
      .iter()
      .any(|key| text_of(badge, key).contains(MOD_ICON_URL));
   if is_mod {
      return keep_mod(options, badge, &text_of(badge, "name"));
   }
   let nitro_boost = badge
      .get("badge_id")
      .and_then(|id| id.unsigned())
      .is_some_and(|id| NITRO_BOOST_IDS.contains(&id));
   !(options.hide_nitro_boost && nitro_boost && !own)
}

/// `data` with its `badges` array filtered, or none when nothing was dropped.
fn filtered(data: &mut Value, keep: impl Fn(&Value) -> bool) -> Option<String> {
   let badges = data.get("badges")?;
   if badges.kind() != Kind::Array {
      return None;
   }
   let items = badges.items();
   let total = items.len();
   let kept = items
      .into_iter()
      .filter(|badge| badge.kind() != Kind::Object || keep(badge))
      .map(|badge| badge.to_text())
      .collect::<Vec<_>>();
   if kept.len() == total {
      return None;
   }
   if !data.set("badges", &format!("[{}]", kept.join(","))) {
      return None;
   }
   Some(data.to_text())
}

/// Lets GlobalBadges, which has the donor lists, know whether to leave them
/// out. It asks for as long as this plugin is on.
fn share_block(on: bool) {
   let _ = call(
      Surface::PluginStore.name(),
      PluginStoreOp::Share.name(),
      &format!("{{\"key\":\"blockDonorLists\",\"value\":{on}}}"),
   );
}

struct HideClientBadges;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [discord_write, surfaces],
   description: "Hides client mod badges (Vencord and Equicord donor, custom and contributor badges, other mods' badges and plugin badges) so profiles only show Discord's own badges.",
   version: "0.2.0",
   min_sunbird: "2027.01.02.0130",
   author: "Cindercord",
)]
impl Plugin for HideClientBadges {
   async fn init() -> Result<(), String> {
      let _ = call(
         Surface::SettingsPages.name(),
         SettingsPagesOp::StyleFields.name(),
         FIELDS,
      );
      share_block(Options::load().block_donors);
      drop(hook());
      defer(Hook::Profile.into(), 0);
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      share_block(options.block_donors);
   }

   async fn deferred(_tag: Hook, _id: u64) {
      // Plugins start one after another, so the first turns come quickly.
      let mut wait = FIRST_REORDER_MS;
      let mut replaced = Vec::new();
      loop {
         sleep(wait).await;
         replaced.retain_mut(|(age, _)| {
            *age += wait;
            *age < OVERLAP_MS
         });
         replaced.push((0, hook()));
         wait = (wait * 2).min(REORDER_MS);
      }
   }

   async fn discord_rewrite_response(
      tag: Hook,
      request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if !(200..300).contains(&status) {
         return None;
      }
      let options = Options::load();
      let own = is_own(&request.path);
      if options.keep_own && own {
         return None;
      }
      let mut data = Value::parse(&body.text()?)?;
      if data.kind() != Kind::Object {
         return None;
      }
      let text = match tag {
         Hook::Profile => filtered(&mut data, |badge| keep_profile_badge(&options, badge))?,
         Hook::Badges => filtered(&mut data, |badge| keep_directory_badge(&options, badge, own))?,
      };
      Some(Response { status, body: text })
   }
}
