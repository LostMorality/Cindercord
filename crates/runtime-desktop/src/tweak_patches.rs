//! The round 2 tweaks, registered before their patches: one module per
//! tweak, each with `install`, `acquire` and `release` like
//! [`crate::no_unblock_to_jump`]. [`crate::holds`] holds them as
//! [`crate::holds::Hold::Patch`].

use phoenix_hook::image::Image;

use crate::{
   health::feature,
   located::LazyIndex,
   advanced_permissions,
   always_expand_profiles,
   connection_links,
   avatar_zoom,
   bypass_pin_prompt,
   cancel_friend_request,
   force_role_icon,
   hide_collapsed_channels,
   gif_favorites,
   hide_muted_voice_indicator,
   fix_codeblock_gap,
   max_accounts,
   menu_quick_reactions,
   more_user_tags,
   muted_servers_activity_badge,
   never_pause_previews,
   no_adopt_tag_prompt,
   no_default_hang_status,
   no_forward_nsfw_check,
   no_mirrored_camera,
   no_modal_animation,
   no_onboarding_requirements,
   no_permission_lockout,
   no_quests_on_startup,
   normalize_message_links,
   plain_status_icons,
   plain_typing_dots,
   members::plain_names,
   own_activity_buttons,
   user_panel_roll,
   remove_activity_section,
   remove_channel_suggestions,
   reply_commands,
   server_tags,
   show_poll_vote_counts,
   show_resource_channels,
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
   PlainStatusIcons,
   ColorMobileStatus,
   RemoveActivitySection,
   RemoveChannelSuggestions,
   NeverPausePreviews,
   HideCollapsedChannels,
   ShowResourceChannels,
   NoSettingsAnimation,
   ShowAllBadges,
   HideMutedVoiceIndicator,
   ForceRoleIcon,
   FixCodeblockGap,
   /// The count shown.
   MenuQuickReactions(u8),
   /// The highest zoom.
   AvatarZoom(u8),
   /// The accounts saved, 0 for any number.
   MaxAccounts(u32),
   AlwaysExpandProfiles,
   GifFavorites,
   ConnectionLinks,
   OwnActivityButtons,
   AlwaysShowUsername,
   PlainMemberNames,
   HideServerTags,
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
         Self::PlainStatusIcons => "status shapes",
         Self::ColorMobileStatus => "phone status color",
         Self::RemoveActivitySection => "member list activity section",
         Self::RemoveChannelSuggestions => "channel list suggested section",
         Self::NeverPausePreviews => "preview pause",
         Self::HideCollapsedChannels => "collapsed categories",
         Self::ShowResourceChannels => "resource channels",
         Self::NoSettingsAnimation => "settings animation",
         Self::ShowAllBadges => "badge cap",
         Self::HideMutedVoiceIndicator => "muted voice indicator",
         Self::ForceRoleIcon => "compact role icon",
         Self::FixCodeblockGap => "code block gap",
         Self::MenuQuickReactions(_) => "menu quick reactions",
         Self::AvatarZoom(_) => "avatar zoom",
         Self::MaxAccounts(_) => "saved accounts",
         Self::AlwaysExpandProfiles => "profile popouts",
         Self::GifFavorites => "GIF picker favorites",
         Self::ConnectionLinks => "connection links",
         Self::OwnActivityButtons => "own activity buttons",
         Self::AlwaysShowUsername => "account panel roll",
         Self::PlainMemberNames => "member name styles",
         Self::HideServerTags => "server tags",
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
         Self::PlainStatusIcons => plain_status_icons::acquire(),
         Self::ColorMobileStatus => plain_status_icons::acquire_phones(),
         Self::RemoveActivitySection => remove_activity_section::acquire(),
         Self::RemoveChannelSuggestions => remove_channel_suggestions::acquire(),
         Self::NeverPausePreviews => never_pause_previews::acquire(),
         Self::HideCollapsedChannels => hide_collapsed_channels::acquire(),
         Self::ShowResourceChannels => show_resource_channels::acquire(),
         Self::NoSettingsAnimation => settings_pages::acquire(),
         Self::ShowAllBadges => show_all_badges::acquire(),
         Self::HideMutedVoiceIndicator => hide_muted_voice_indicator::acquire(),
         Self::ForceRoleIcon => force_role_icon::acquire(),
         Self::FixCodeblockGap => fix_codeblock_gap::acquire(),
         Self::MenuQuickReactions(count) => menu_quick_reactions::acquire(count),
         Self::AvatarZoom(zoom) => avatar_zoom::acquire(zoom),
         Self::MaxAccounts(count) => max_accounts::acquire(count),
         Self::AlwaysExpandProfiles => always_expand_profiles::acquire(),
         Self::GifFavorites => gif_favorites::acquire(),
         Self::ConnectionLinks => connection_links::acquire(),
         Self::OwnActivityButtons => own_activity_buttons::acquire(),
         Self::AlwaysShowUsername => user_panel_roll::acquire(),
         Self::PlainMemberNames => plain_names::acquire(),
         Self::HideServerTags => server_tags::acquire(),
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
         Self::PlainStatusIcons => plain_status_icons::release(),
         Self::ColorMobileStatus => plain_status_icons::release_phones(),
         Self::RemoveActivitySection => remove_activity_section::release(),
         Self::RemoveChannelSuggestions => remove_channel_suggestions::release(),
         Self::NeverPausePreviews => never_pause_previews::release(),
         Self::HideCollapsedChannels => hide_collapsed_channels::release(),
         Self::ShowResourceChannels => show_resource_channels::release(),
         Self::NoSettingsAnimation => settings_pages::release(),
         Self::ShowAllBadges => show_all_badges::release(),
         Self::HideMutedVoiceIndicator => hide_muted_voice_indicator::release(),
         Self::ForceRoleIcon => force_role_icon::release(),
         Self::FixCodeblockGap => fix_codeblock_gap::release(),
         Self::MenuQuickReactions(count) => menu_quick_reactions::release(count),
         Self::AvatarZoom(zoom) => avatar_zoom::release(zoom),
         Self::MaxAccounts(count) => max_accounts::release(count),
         Self::AlwaysExpandProfiles => always_expand_profiles::release(),
         Self::GifFavorites => gif_favorites::release(),
         Self::ConnectionLinks => connection_links::release(),
         Self::OwnActivityButtons => own_activity_buttons::release(),
         Self::AlwaysShowUsername => user_panel_roll::release(),
         Self::PlainMemberNames => plain_names::release(),
         Self::HideServerTags => server_tags::release(),
      }
   }
}

/// Finds every round 2 patch's sites, from [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &LazyIndex<'_>) {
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
   feature("plain_status_icons", || plain_status_icons::install(image, ix));
   feature("server_tags", || server_tags::install(image, ix));
   feature("own_activity_buttons", || own_activity_buttons::install(ix));
   feature("user_panel_roll", || user_panel_roll::install(ix));
   feature("remove_activity_section", || remove_activity_section::install(ix));
   feature("remove_channel_suggestions", || remove_channel_suggestions::install(ix));
   // Only mapped there, so elsewhere they are no failed patches.
   if cfg!(all(windows, target_arch = "x86_64")) {
      feature("never_pause_previews", || never_pause_previews::install(ix));
      feature("hide_collapsed_channels", || hide_collapsed_channels::install(ix));
      feature("show_resource_channels", || show_resource_channels::install(ix));
   }
   feature("menu_quick_reactions", || menu_quick_reactions::install(ix));
   feature("settings_pages", || settings_pages::install(ix));
   feature("show_all_badges", || show_all_badges::install(ix));
   feature("hide_muted_voice_indicator", || hide_muted_voice_indicator::install(ix));
   feature("force_role_icon", || force_role_icon::install(ix));
   feature("fix_codeblock_gap", || fix_codeblock_gap::install(ix));
}
