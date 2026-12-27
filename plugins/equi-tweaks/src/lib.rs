//! Port of Equicord's EquiTweaks.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/equiTweaks

use std::cell::RefCell;

use exports::sunbird::plugin::messages_handler;
use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Response,
      Route,
   },
   discord_write::intercept_responses,
   entities::Body,
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   messages::{
      SendHook,
      hook_send,
   },
   sounds::{
      SoundSource,
      names,
      replace,
   },
   tweaks::Held,
   types::Place,
};

/// Every option is a switch. The native ones hold their tweak while on, which
/// the host takes and lets go as the switch flips, so they need no restart.
#[derive(sunbird_sdk::Settings)]
#[expect(
   dead_code,
   reason = "the host holds the tweak behind each native switch itself"
)]
struct Options {
   #[setting(
      key = "noMirroredCamera",
      title = "No Mirrored Camera",
      description = "Prevents the camera from being mirrored on your screen",
      default = false,
      tweak = NoMirroredCamera
   )]
   no_mirrored_camera:           bool,
   #[setting(
      key = "removeActivitySection",
      title = "Remove Activity Section",
      description = "Removes the activity section above member list",
      default = false,
      tweak = RemoveActivitySection
   )]
   remove_activity_section:      bool,
   #[setting(
      key = "forceRoleIcon",
      title = "Force Role Icon",
      description = "Forces role icons to display next to messages in compact mode",
      default = false,
      tweak = ForceRoleIcon
   )]
   force_role_icon:              bool,
   #[setting(
      key = "accountStandingButton",
      title = "Account Standing Button",
      description = "Show an account standing button in the header bar",
      default = false,
      tweak = AccountStandingButton
   )]
   account_standing_button:      bool,
   #[setting(
      key = "restoreFileDownloadButton",
      title = "Restore File Download Button",
      description = "Adds back the Download button at the top right corner of files",
      default = false,
      tweak = RestoreFileDownloadButton
   )]
   restore_file_download_button: bool,
   #[setting(
      key = "noBulletPoints",
      title = "No Bullet Points",
      description = "Stops you from typing markdown bullet points (stinky)",
      default = false
   )]
   no_bullet_points:             bool,
   #[setting(
      key = "noModalAnimation",
      title = "No Modal Animation",
      description = "Remove the 300ms long animation when opening or closing modals",
      default = false,
      tweak = NoModalAnimation
   )]
   no_modal_animation:           bool,
   #[setting(
      key = "disableAdoptTagPrompt",
      title = "Disable Adopt Tag Prompt",
      description = "Disable the prompt to adopt tags",
      default = false,
      tweak = NoAdoptTagPrompt
   )]
   no_adopt_tag_prompt:          bool,
   #[setting(
      key = "disableHolidayNotifications",
      title = "Disable Holiday Notifications",
      description = "Always use Discord's default notification sounds",
      default = false
   )]
   no_holiday_notifications:     bool,
   #[setting(
      key = "hideVoiceIndicatorForMutedChannels",
      title = "Hide Voice Indicator For Muted Channels",
      description = "Hide voice indicator in server list when only active channels are muted",
      default = false,
      tweak = HideMutedVoiceIndicator
   )]
   hide_muted_voice_indicator:   bool,
   #[setting(
      key = "noOnboarding",
      title = "No Onboarding",
      description = "Skips the server onboarding by gaslighting it",
      default = false
   )]
   no_onboarding:                bool,
   #[setting(
      key = "removeChannelSuggestions",
      title = "Remove Channel Suggestions",
      description = "Removes the Suggested channels category from the server sidebar",
      default = false,
      tweak = RemoveChannelSuggestions
   )]
   remove_channel_suggestions:   bool,
   #[setting(
      key = "showAllBadges",
      title = "Show All Badges",
      description = "Shows every profile badge instead of collapsing the rest behind +n",
      default = false,
      tweak = ShowAllBadges
   )]
   show_all_badges:              bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Send,
   Onboarding,
}

struct Hooks {
   _send:       SendHook,
   _onboarding: Interceptor,
}

/// Every sound a soundpack plays, and the usual sound it stands in for.
const PACK_SOUNDS: [(&str, &str); 25] = [
   ("bit_message1", "message1"),
   ("bop_message1", "message1"),
   ("ducky_message1", "message1"),
   ("lofi_message1", "message1"),
   ("asmr_message1", "message1"),
   ("discodo", "message1"),
   ("halloween_message1", "message1"),
   ("halloween_call_calling", "call_calling"),
   ("halloween_call_ringing", "call_ringing"),
   ("halloween_deafen", "deafen"),
   ("halloween_disconnect", "disconnect"),
   ("halloween_mute", "mute"),
   ("halloween_undeafen", "undeafen"),
   ("halloween_unmute", "unmute"),
   ("halloween_user_join", "user_join"),
   ("halloween_user_leave", "user_leave"),
   ("winter_call_calling", "call_calling"),
   ("winter_call_ringing", "call_ringing"),
   ("winter_deafen", "deafen"),
   ("winter_disconnect", "disconnect"),
   ("winter_mute", "mute"),
   ("winter_undeafen", "undeafen"),
   ("winter_unmute", "unmute"),
   ("winter_user_join", "user_join"),
   ("winter_user_leave", "user_leave"),
];

thread_local! {
   /// The soundpack sounds playing as the usual ones, given back when dropped.
   static CLASSIC: RefCell<Vec<Held>> = const { RefCell::new(Vec::new()) };
   static HOOKS: RefCell<Option<Hooks>> = const { RefCell::new(None) };
}

/// Has every soundpack sound this build bundles play as the usual one while
/// `on`, which is what the classic soundpack does.
fn sync_soundpack(on: bool) {
   if !on {
      CLASSIC.set(Vec::new());
      return;
   }
   if CLASSIC.with_borrow(|held| !held.is_empty()) {
      return;
   }
   let bundled = match names() {
      Ok(bundled) => bundled,
      Err(err) => {
         write(
            Level::Warn,
            &format!("Soundpacks still play here: {}", err.name()),
         );
         return;
      },
   };
   let has = |name: &str| bundled.iter().any(|sound| sound == name);
   let held = PACK_SOUNDS
      .iter()
      .filter(|(sound, usual)| has(sound) && has(usual))
      .filter_map(|&(sound, usual)| {
         replace(sound, &SoundSource::Bundled(usual.to_owned()), 100)
            .inspect_err(|err| write(Level::Warn, &format!("{sound}: {}", err.name())))
            .ok()
      })
      .collect();
   CLASSIC.set(held);
}

/// Escapes a `-`, `*` or `+` that starts a line and is followed by spaces, so
/// Discord shows it as typed instead of as a list.
fn escape_bullets(text: &str) -> Option<String> {
   let mut out = String::with_capacity(text.len() + 8);
   let mut changed = false;
   for (index, line) in text.split('\n').enumerate() {
      if index > 0 {
         out.push('\n');
      }
      let body = line.trim_start();
      let indent = &line[..line.len() - body.len()];
      let mut chars = body.chars();
      let marker = chars.next();
      let rest = chars.as_str();
      let after = rest.trim_start();
      match marker {
         Some(marker @ ('-' | '*' | '+')) if after.len() < rest.len() => {
            out.push_str(indent);
            out.push('\\');
            out.push(marker);
            out.push(' ');
            out.push_str(after);
            changed = true;
         },
         _ => out.push_str(line),
      }
   }
   changed.then_some(out)
}

struct EquiTweaks;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [discord_write, messages],
   description: "A collection of small tweaks and fixes for Discord.",
   version: "1.0.4",
   min_sunbird: "2026.12.20.1823",
   author: "thororen, verticalsync., hs50, Key, SerStars, mja00, omaw, Samwich, AutumnVN, August (auggeeo), secp192k1, tie, ItzMeShadow999, luqenov, lethied",
   tags: Hook,
)]
impl Plugin for EquiTweaks {
   async fn init() -> Result<(), String> {
      let onboarding = intercept_responses(Hook::Onboarding.into(), &Route {
         method:   Some(Method::Get),
         endpoint: Endpoint::Path(Pattern {
            prefix: "/guilds/".to_owned(),
            suffix: Some("/onboarding".to_owned()),
         }),
      });
      HOOKS.set(Some(Hooks {
         _send:       hook_send(Hook::Send.into()),
         _onboarding: onboarding,
      }));
      sync_soundpack(Options::load().no_holiday_notifications);
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      if key == OptionsKey::NoHolidayNotifications {
         sync_soundpack(options.no_holiday_notifications);
      }
   }

   fn send(_tag: Hook, text: String, _place: Place) -> messages_handler::Verdict {
      if !Options::load().no_bullet_points {
         return messages_handler::Verdict::Keep;
      }
      match escape_bullets(&text) {
         Some(escaped) => messages_handler::Verdict::Replace(escaped),
         None => messages_handler::Verdict::Keep,
      }
   }

   async fn discord_rewrite_response(
      tag: Hook,
      _request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if tag != Hook::Onboarding || !(200..300).contains(&status) || !Options::load().no_onboarding
      {
         return None;
      }
      let json = Value::parse(&body.text()?)?;
      if json.kind() != Kind::Object || json.get("enabled")?.boolean() != Some(true) {
         return None;
      }
      json.set("enabled", "false").then(|| {
         Response {
            status,
            body: json.to_text(),
         }
      })
   }
}
