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
};
use sunbird_sdk::Api;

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

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   Profile,
   Badges,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "hideAll",
      title = "Hide mod badges",
      description = "Hide every client mod badge on profiles and in the badge window",
      default = true
   )]
   hide_mods:         bool,
   #[setting(
      key = "keepOwn",
      title = "Keep my own badges",
      description = "Leave your own profile alone, so you still see all of your own badges",
      default = false
   )]
   keep_own:          bool,
   #[setting(
      key = "keepContributors",
      title = "Keep contributors",
      description = "Keep client mod contributor and translator badges",
      default = false
   )]
   keep_contributors: bool,
   #[setting(
      key = "hideNitroBoost",
      title = "Hide Nitro and boosts",
      description = "Also hide Discord's own Nitro and server boost badges on profiles",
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

/// Whether a badge stays, given whether it is a mod badge and the text naming it.
fn keep(options: &Options, is_mod: bool, name: &str, id: &str) -> bool {
   if is_mod {
      return !options.hide_mods || (options.keep_contributors && contributor(name));
   }
   !(options.hide_nitro_boost && nitro_or_boost(id))
}

fn keep_profile_badge(options: &Options, badge: &Value) -> bool {
   let icon = text_of(badge, "icon");
   let url = text_of(badge, "simple_icon_url");
   let is_mod = icon.starts_with(MOD_ICON) || url.contains(MOD_ICON_URL);
   keep(options, is_mod, &text_of(badge, "description"), &text_of(badge, "id"))
}

fn keep_directory_badge(options: &Options, badge: &Value) -> bool {
   let is_mod = ["simple_icon_url", "simple_icon_raster_url", "complex_icon_static_url"]
      .iter()
      .any(|key| text_of(badge, key).contains(MOD_ICON_URL));
   // Discord's own entries here carry numeric ids with no Nitro or boost name to match, so only
   // mod badges are filtered in the badge window.
   !is_mod || keep(options, true, &text_of(badge, "name"), "")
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

struct HideClientBadges;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [discord_write],
   description: "Hides client mod badges, and optionally Nitro and boost badges, so profiles show only Discord's own",
   version: "0.1.1",
   author: "Cindercord",
)]
impl Plugin for HideClientBadges {
   async fn init() -> Result<(), String> {
      drop(hook());
      defer(Hook::Profile.into(), 0);
      Ok(())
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
      if !options.hide_mods && !options.hide_nitro_boost {
         return None;
      }
      if options.keep_own && is_own(&request.path) {
         return None;
      }
      let mut data = Value::parse(&body.text()?)?;
      if data.kind() != Kind::Object {
         return None;
      }
      let text = match tag {
         Hook::Profile => filtered(&mut data, |badge| keep_profile_badge(&options, badge))?,
         Hook::Badges => filtered(&mut data, |badge| keep_directory_badge(&options, badge))?,
      };
      Some(Response { status, body: text })
   }
}
