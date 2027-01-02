//! Port of Equicord's EquiTweaks.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/equiTweaks
//!
//! Two of its options have nothing to switch here: JSON Gateway, as this
//! client's gateway already speaks JSON, and Enable Auto Correct, whose
//! browser correction Discord's own message box has none of.

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::messages_handler;
use sunbird::plugin::{
   commands::{
      Command,
      CommandShape,
      Invocation,
      Outcome,
      declare_command,
   },
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Response,
      Route,
      get,
   },
   discord_write::{
      Write,
      WriteMethod,
      intercept_responses,
      send,
   },
   entities::Body,
   host::sleep,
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
   rewrite::enqueue,
   sounds::{
      SoundSource,
      names,
      replace,
   },
   surfaces::{
      Listener,
      listen,
   },
   tweaks::{
      Held,
      take,
   },
   types::Place,
   ui::current_place,
};
use sunbird_sdk::{
   ComposerKind,
   Surface,
   Tweak,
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
      key = "showYourOwnActivityButtons",
      title = "Show Your Own Activity Buttons",
      description = "Discord hides your own activity buttons for some reason",
      default = false,
      tweak = OwnActivityButtons
   )]
   own_activity_buttons:         bool,
   #[setting(
      key = "refreshSlashCommands",
      title = "Refresh Slash Commands",
      description = "Refreshes Slash Commands to show newly added commands without restarting your \
                     client.",
      default = false
   )]
   refresh_slash_commands:       bool,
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
   #[setting(
      key = "gifPickerTyping",
      title = "Gif Picker Typing",
      description = "Shows you as typing while the GIF picker is open",
      default = false
   )]
   gif_picker_typing:            bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Send,
   Onboarding,
   Refresh,
   GifPicker,
}

struct Hooks {
   _send:       SendHook,
   _onboarding: Interceptor,
   /// Clickable Xbox and Epic Games accounts.
   _links:      Option<Held>,
}

/// How often Discord hears of typing again while the GIF picker is open.
const TYPING_MS: u32 = 8000;
/// The gateway event that says a server's commands have another version.
const COMMANDS_CHANGED: &str = "GUILD_APPLICATION_COMMAND_INDEX_UPDATE";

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
   static REFRESH: RefCell<Option<Command>> = const { RefCell::new(None) };
   static PICKER: RefCell<Option<Listener>> = const { RefCell::new(None) };
   /// Counts the GIF picker's openings and closings, so typing stops with the
   /// one it began for.
   static OPENED: Cell<u64> = const { Cell::new(0) };
}

/// Has /refresh-commands while `on`.
fn sync_refresh(on: bool) {
   if !on {
      REFRESH.set(None);
      return;
   }
   if REFRESH.with_borrow(Option::is_some) {
      return;
   }
   match declare_command(
      Hook::Refresh.into(),
      "refresh-commands",
      "Refresh Slash Commands",
      None,
      &CommandShape::Options(Vec::new()),
   ) {
      Ok(command) => REFRESH.set(Some(command)),
      Err(err) => write(Level::Warn, &format!("no /refresh-commands: {err:?}")),
   }
}

/// Hears of the GIF picker while `on`.
fn sync_picker(on: bool) {
   OPENED.set(OPENED.get() + 1);
   if !on {
      PICKER.set(None);
      return;
   }
   if PICKER.with_borrow(Option::is_some) {
      return;
   }
   match listen(
      Hook::GifPicker.into(),
      Surface::Composer.name(),
      ComposerKind::GifPicker.name(),
      "null",
   ) {
      Ok(listener) => PICKER.set(Some(listener)),
      Err(err) => write(Level::Warn, &format!("no typing in the GIF picker: {}", err.name())),
   }
}

/// Shows the user as typing in `channel` until the picker of `opening` goes.
async fn keep_typing(channel: u64, opening: u64) {
   while OPENED.get() == opening {
      let typing = Write {
         method: WriteMethod::Post,
         path:   format!("/channels/{channel}/typing"),
         body:   None,
      };
      if let Err(err) = send(typing).await {
         write(Level::Info, &format!("typing in {channel}: {err:?}"));
      }
      sleep(TYPING_MS).await;
   }
}

/// Tells Discord the version its server's commands have by now, so it loads
/// them again where its own are older.
async fn refresh_commands(guild: u64) -> Result<(), String> {
   let answer = get(format!("/guilds/{guild}/application-command-index"))
      .await
      .map_err(|err| format!("{err:?}"))?;
   if !(200..300).contains(&answer.status) {
      return Err(format!("Discord answered {}", answer.status));
   }
   let version = Value::parse(&answer.body)
      .and_then(|index| {
         let version = index.get("version")?;
         version
            .text()
            .or_else(|| Some(version.unsigned()?.to_string()))
      })
      .filter(|version| !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit()))
      .ok_or("the commands came without a version")?;
   enqueue(
      COMMANDS_CHANGED,
      &format!(r#"{{"guild_id":"{guild}","version":"{version}"}}"#),
   )
   .map_err(|err| format!("{err:?}"))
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
   grants: [discord_write, gateway, messages, rewrite, surfaces],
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
         _links:      take(Tweak::ConnectionLinks.name())
            .inspect_err(|err| {
               write(
                  Level::Info,
                  &format!("Xbox and Epic Games accounts stay plain: {}", err.name()),
               );
            })
            .ok(),
      }));
      let options = Options::load();
      sync_soundpack(options.no_holiday_notifications);
      sync_refresh(options.refresh_slash_commands);
      sync_picker(options.gif_picker_typing);
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      match key {
         OptionsKey::NoHolidayNotifications => sync_soundpack(options.no_holiday_notifications),
         OptionsKey::RefreshSlashCommands => sync_refresh(options.refresh_slash_commands),
         OptionsKey::GifPickerTyping => sync_picker(options.gif_picker_typing),
         _ => {},
      }
   }

   async fn invoked(_tag: Hook, _invocation: Invocation, place: Place) -> Outcome {
      let refreshed = match place.guild {
         Some(guild) => refresh_commands(guild).await,
         None => Err("only a server's commands can be refreshed".to_owned()),
      };
      Outcome::Reply(match refreshed {
         Ok(()) => "Slash Commands refreshed successfully.".to_owned(),
         Err(err) => {
            write(
               Level::Error,
               &format!("[refreshSlashCommands] Failed to refresh commands: {err}"),
            );
            "Failed to refresh commands. Check console for details.".to_owned()
         },
      })
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      if tag != Hook::GifPicker {
         return;
      }
      let opening = OPENED.get() + 1;
      OPENED.set(opening);
      let open = Value::parse(&payload).and_then(|payload| payload.get("open")?.boolean());
      if open == Some(true)
         && let Some(channel) = current_place().channel
      {
         keep_typing(channel, opening).await;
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
