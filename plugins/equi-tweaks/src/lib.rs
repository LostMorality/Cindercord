use std::cell::RefCell;

mod equi_tweaks_1;
mod equi_tweaks_2;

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
   messages::{
      SendHook,
      hook_send,
   },
   types::Place,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "noBulletPoints",
      title = "No bullet points",
      description = "Stops you from typing markdown bullet points",
      default = false
   )]
   no_bullet_points: bool,
   #[setting(
      key = "noOnboarding",
      title = "Skip onboarding",
      description = "Skips the server onboarding by telling Discord it is turned off",
      default = false
   )]
   no_onboarding: bool,
   #[setting(
      key = "noModalAnimation",
      title = "No modal animation",
      description = "Removes the 300ms animation when opening or closing dialogs. Restart Discord to apply",
      default = false
   )]
   no_modal_animation: bool,
   #[setting(
      key = "noMirroredCamera",
      title = "No mirrored camera",
      description = "Stops your own camera preview from being mirrored. Restart Discord to apply",
      default = false
   )]
   no_mirrored_camera: bool,
   #[setting(
      key = "removeActivitySection",
      title = "Remove activity section",
      description = "Removes the activity section above the member list. Restart Discord to apply",
      default = false
   )]
   remove_activity_section: bool,
   #[setting(
      key = "showAllBadges",
      title = "Show all badges",
      description = "Shows every profile badge instead of collapsing the rest behind +n. Restart Discord to apply",
      default = false
   )]
   show_all_badges: bool,
   #[setting(
      key = "hideVoiceIndicatorForMutedChannels",
      title = "Hide muted voice indicator",
      description = "Hides the server list voice indicator when every active voice channel is muted. Restart Discord to apply",
      default = false
   )]
   hide_muted_voice_indicator: bool,
   #[setting(
      key = "removeChannelSuggestions",
      title = "Remove channel suggestions",
      description = "Removes the Suggested channels category from the server sidebar. Restart Discord to apply",
      default = false
   )]
   remove_channel_suggestions: bool,
   #[setting(
      key = "disableAdoptTagPrompt",
      title = "No adopt tag prompt",
      description = "Stops the prompt to adopt a server tag. Restart Discord to apply",
      default = false
   )]
   no_adopt_tag_prompt: bool,
   #[setting(
      key = "restoreFileDownloadButton",
      title = "File download button",
      description = "Adds back the Download button at the top right of files. Restart Discord to apply",
      default = false
   )]
   restore_file_download_button: bool,
   #[setting(
      key = "forceRoleIcon",
      title = "Force role icons",
      description = "Shows role icons next to names in compact mode. Restart Discord to apply",
      default = false
   )]
   force_role_icon: bool,
   #[setting(
      key = "accountStandingButton",
      title = "Account standing button",
      description = "Shows an Account Standing button in the header bar. Restart Discord to apply",
      default = false
   )]
   account_standing_button: bool,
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

thread_local! {
   static HOOKS: RefCell<Option<Hooks>> = const { RefCell::new(None) };
}

/// Escapes a `-`, `*` or `+` that starts a line and is followed by spaces, so Discord shows it
/// as typed instead of as a list.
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
   description: "Small tweaks: no markdown bullet points and skipped server onboarding",
   version: "1.0.0",
   author: "Cindercord",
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
      let options = Options::load();
      equi_tweaks_1::hold(&options);
      equi_tweaks_2::hold(&options);
      HOOKS.set(Some(Hooks {
         _send:       hook_send(Hook::Send.into()),
         _onboarding: onboarding,
      }));
      Ok(())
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
      if tag != Hook::Onboarding || !(200..300).contains(&status) || !Options::load().no_onboarding {
         return None;
      }
      let json = Value::parse(&body.text()?)?;
      if json.kind() != Kind::Object || json.get("enabled")?.boolean() != Some(true) {
         return None;
      }
      json.set("enabled", "false").then(|| Response {
         status,
         body: json.to_text(),
      })
   }
}
