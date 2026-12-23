//! The round 2 tweaks, registered before their patches: one module per
//! tweak, each with `install`, `acquire` and `release` like
//! [`crate::no_unblock_to_jump`]. [`crate::holds`] holds them as
//! [`crate::holds::Hold::Patch`].

use crate::{
   health::feature,
   located::LazyIndex,
   advanced_permissions,
   bypass_pin_prompt,
   cancel_friend_request,
   force_role_icon,
   hide_muted_voice_indicator,
   fix_codeblock_gap,
   menu_quick_reactions,
   more_user_tags,
   muted_servers_activity_badge,
   no_adopt_tag_prompt,
   no_default_hang_status,
   no_forward_nsfw_check,
   no_mirrored_camera,
   no_modal_animation,
   no_onboarding_requirements,
   no_permission_lockout,
   no_quests_on_startup,
   normalize_message_links,
   plain_typing_dots,
   remove_activity_section,
   remove_channel_suggestions,
   reply_commands,
   show_poll_vote_counts,
   settings_pages,
   show_all_badges,
   skip_blocked_profile_prompt,
   spotify_premium,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Patch {
   CommandsWhileReplying,
   BypassPinPrompt,
   SkipBlockedProfilePrompt,
   CancelFriendRequest,
   NoForwardNsfwCheck,
   ShowPollVoteCounts,
   AdvancedPermissions,
   NoPermissionLockout,
   NoOnboardingRequirements,
   SpotifyPremium,
   NormalizeMessageLinks,
   MoreUserTags,
   NoDefaultHangStatus,
   MutedServersActivityBadge,
   NoMirroredCamera,
   NoModalAnimation,
   NoAdoptTagPrompt,
   NoQuestsOnStartup,
   PlainTypingDots,
   RemoveActivitySection,
   RemoveChannelSuggestions,
   NoSettingsAnimation,
   ShowAllBadges,
   HideMutedVoiceIndicator,
   ForceRoleIcon,
   FixCodeblockGap,
   /// The count shown.
   MenuQuickReactions(u8),
}

impl Patch {
   /// What the patch changes, for a plugin whose hold this build lacks.
   pub const fn what(self) -> &'static str {
      match self {
         Self::CommandsWhileReplying => "commands while replying",
         Self::BypassPinPrompt => "pin prompt",
         Self::SkipBlockedProfilePrompt => "blocked profile prompt",
         Self::CancelFriendRequest => "friend request button",
         Self::NoForwardNsfwCheck => "forward NSFW check",
         Self::ShowPollVoteCounts => "poll vote counts",
         Self::AdvancedPermissions => "advanced permissions",
         Self::NoPermissionLockout => "permission lockout check",
         Self::NoOnboardingRequirements => "onboarding requirements check",
         Self::SpotifyPremium => "Spotify premium check",
         Self::NormalizeMessageLinks => "message link host",
         Self::MoreUserTags => "user tags",
         Self::NoDefaultHangStatus => "default hang status",
         Self::MutedServersActivityBadge => "muted server badge",
         Self::NoMirroredCamera => "camera preview mirror",
         Self::NoModalAnimation => "modal animation",
         Self::NoAdoptTagPrompt => "adopt tag prompt",
         Self::NoQuestsOnStartup => "quests on startup",
         Self::PlainTypingDots => "typing styles",
         Self::RemoveActivitySection => "member list activity section",
         Self::RemoveChannelSuggestions => "channel list suggested section",
         Self::NoSettingsAnimation => "settings animation",
         Self::ShowAllBadges => "badge cap",
         Self::HideMutedVoiceIndicator => "muted voice indicator",
         Self::ForceRoleIcon => "compact role icon",
         Self::FixCodeblockGap => "code block gap",
         Self::MenuQuickReactions(_) => "menu quick reactions",
      }
   }

   /// Turns the patch on for one more hold. False where this build lacks it.
   pub fn acquire(self) -> bool {
      match self {
         Self::CommandsWhileReplying => reply_commands::acquire(),
         Self::BypassPinPrompt => bypass_pin_prompt::acquire(),
         Self::SkipBlockedProfilePrompt => skip_blocked_profile_prompt::acquire(),
         Self::CancelFriendRequest => cancel_friend_request::acquire(),
         Self::NoForwardNsfwCheck => no_forward_nsfw_check::acquire(),
         Self::ShowPollVoteCounts => show_poll_vote_counts::acquire(),
         Self::AdvancedPermissions => advanced_permissions::acquire(),
         Self::NoPermissionLockout => no_permission_lockout::acquire(),
         Self::NoOnboardingRequirements => no_onboarding_requirements::acquire(),
         Self::SpotifyPremium => spotify_premium::acquire(),
         Self::NormalizeMessageLinks => normalize_message_links::acquire(),
         Self::MoreUserTags => more_user_tags::acquire(),
         Self::NoDefaultHangStatus => no_default_hang_status::acquire(),
         Self::MutedServersActivityBadge => muted_servers_activity_badge::acquire(),
         Self::NoMirroredCamera => no_mirrored_camera::acquire(),
         Self::NoModalAnimation => no_modal_animation::acquire(),
         Self::NoAdoptTagPrompt => no_adopt_tag_prompt::acquire(),
         Self::NoQuestsOnStartup => no_quests_on_startup::acquire(),
         Self::PlainTypingDots => plain_typing_dots::acquire(),
         Self::RemoveActivitySection => remove_activity_section::acquire(),
         Self::RemoveChannelSuggestions => remove_channel_suggestions::acquire(),
         Self::NoSettingsAnimation => settings_pages::acquire(),
         Self::ShowAllBadges => show_all_badges::acquire(),
         Self::HideMutedVoiceIndicator => hide_muted_voice_indicator::acquire(),
         Self::ForceRoleIcon => force_role_icon::acquire(),
         Self::FixCodeblockGap => fix_codeblock_gap::acquire(),
         Self::MenuQuickReactions(count) => menu_quick_reactions::acquire(count),
      }
   }

   /// Drops one hold [`Patch::acquire`] took.
   pub fn release(self) {
      match self {
         Self::CommandsWhileReplying => reply_commands::release(),
         Self::BypassPinPrompt => bypass_pin_prompt::release(),
         Self::SkipBlockedProfilePrompt => skip_blocked_profile_prompt::release(),
         Self::CancelFriendRequest => cancel_friend_request::release(),
         Self::NoForwardNsfwCheck => no_forward_nsfw_check::release(),
         Self::ShowPollVoteCounts => show_poll_vote_counts::release(),
         Self::AdvancedPermissions => advanced_permissions::release(),
         Self::NoPermissionLockout => no_permission_lockout::release(),
         Self::NoOnboardingRequirements => no_onboarding_requirements::release(),
         Self::SpotifyPremium => spotify_premium::release(),
         Self::NormalizeMessageLinks => normalize_message_links::release(),
         Self::MoreUserTags => more_user_tags::release(),
         Self::NoDefaultHangStatus => no_default_hang_status::release(),
         Self::MutedServersActivityBadge => muted_servers_activity_badge::release(),
         Self::NoMirroredCamera => no_mirrored_camera::release(),
         Self::NoModalAnimation => no_modal_animation::release(),
         Self::NoAdoptTagPrompt => no_adopt_tag_prompt::release(),
         Self::NoQuestsOnStartup => no_quests_on_startup::release(),
         Self::PlainTypingDots => plain_typing_dots::release(),
         Self::RemoveActivitySection => remove_activity_section::release(),
         Self::RemoveChannelSuggestions => remove_channel_suggestions::release(),
         Self::NoSettingsAnimation => settings_pages::release(),
         Self::ShowAllBadges => show_all_badges::release(),
         Self::HideMutedVoiceIndicator => hide_muted_voice_indicator::release(),
         Self::ForceRoleIcon => force_role_icon::release(),
         Self::FixCodeblockGap => fix_codeblock_gap::release(),
         Self::MenuQuickReactions(count) => menu_quick_reactions::release(count),
      }
   }
}

/// Finds every round 2 patch's sites, from [`crate::prepare`].
pub fn install(ix: &LazyIndex<'_>) {
   feature("bypass_pin_prompt", || bypass_pin_prompt::install(ix));
   feature("skip_blocked_profile_prompt", || skip_blocked_profile_prompt::install(ix));
   feature("cancel_friend_request", || cancel_friend_request::install(ix));
   feature("no_forward_nsfw_check", || no_forward_nsfw_check::install(ix));
   feature("show_poll_vote_counts", || show_poll_vote_counts::install(ix));
   feature("advanced_permissions", || advanced_permissions::install(ix));
   feature("no_permission_lockout", || no_permission_lockout::install(ix));
   feature("no_onboarding_requirements", || no_onboarding_requirements::install(ix));
   feature("spotify_premium", || spotify_premium::install(ix));
   feature("normalize_message_links", || normalize_message_links::install(ix));
   feature("more_user_tags", || more_user_tags::install(ix));
   feature("no_default_hang_status", || no_default_hang_status::install(ix));
   feature("muted_servers_activity_badge", || muted_servers_activity_badge::install(ix));
   feature("no_mirrored_camera", || no_mirrored_camera::install(ix));
   feature("no_modal_animation", || no_modal_animation::install(ix));
   feature("no_adopt_tag_prompt", || no_adopt_tag_prompt::install(ix));
   feature("no_quests_on_startup", || no_quests_on_startup::install(ix));
   feature("plain_typing_dots", || plain_typing_dots::install(ix));
   feature("remove_activity_section", || remove_activity_section::install(ix));
   feature("remove_channel_suggestions", || remove_channel_suggestions::install(ix));
   feature("menu_quick_reactions", || menu_quick_reactions::install(ix));
   feature("settings_pages", || settings_pages::install(ix));
   feature("show_all_badges", || show_all_badges::install(ix));
   feature("hide_muted_voice_indicator", || hide_muted_voice_indicator::install(ix));
   feature("force_role_icon", || force_role_icon::install(ix));
   feature("fix_codeblock_gap", || fix_codeblock_gap::install(ix));
}
