//! What a platform crate gives the core: its HTTP stack, its view of
//! Phoenix's cache, its share of the `phoenix` API and its way of telling the
//! user things. `phoenix-runtime-mobile` and `phoenix-runtime-desktop`
//! implement it and pass it to [`crate::start`].

use std::{
   ffi::c_void,
   path::{
      Path,
      PathBuf,
   },
   str::FromStr,
   sync::Arc,
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use serde::{
   Deserialize,
   Serialize,
};
use rquickjs::{
   Ctx,
   Object,
};

use crate::{
   account::FrontAccount,
   discord::{
      Authorization,
      DiscordError,
   },
   fetch::{
      FetchError,
      Request,
      Response,
   },
   permissions::{
      Permission,
      Permissions,
   },
   remote,
   store::{
      Rows,
      StoreError,
   },
   update::{
      LoaderUpdates,
      Slot,
      Update,
   },
};

/// A Discord build and the `web/discord.json` `distros` key of the client
/// running it, `linux-aarch64`.
#[derive(Clone, Debug)]
pub struct DiscordBuild {
   pub build:  String,
   pub distro: &'static str,
}

/// What a Go Live share captures and whether it shares sound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
   /// A `screen-handle:`, `window:` or `camera:` id.
   pub source: String,
   pub sound:  bool,
}

/// A source Go Live can share, by the id Discord shares it under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareSource {
   pub id:   String,
   pub name: String,
}

/// What Go Live can share: the displays and cameras in Discord's order, and
/// the window in front unless it is Discord's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareSources {
   pub screens:      Vec<ShareSource>,
   pub cameras:      Vec<ShareSource>,
   pub front_window: Option<ShareSource>,
}

/// What `phoenix.discord.voice` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceAction {
   ToggleMute,
   ToggleDeafen,
   Leave,
}

/// The status an account shows others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountStatus {
   Online,
   Idle,
   DoNotDisturb,
   Invisible,
}

impl AccountStatus {
   /// The name Discord's settings keep.
   #[must_use]
   pub const fn name(self) -> &'static str {
      match self {
         Self::Online => "online",
         Self::Idle => "idle",
         Self::DoNotDisturb => "dnd",
         Self::Invisible => "invisible",
      }
   }
}

/// Where a wasm plugin's button goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MountSlot {
   ComposerActions,
   /// The account row at the foot of the channel list, ahead of Mute.
   /// Desktop only.
   AccountActions,
   HeaderActions,
   ServerList,
   /// Beside the search bar in the GIF picker.
   GifPicker,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconSpec {
   /// A Mana icon by its name in the running build.
   Mana(String),
   Svg(String),
   Url(String),
}

/// A wasm plugin's button, as the platform draws it.
#[derive(Clone, Debug)]
pub struct ButtonSpec {
   pub label:    String,
   pub icon:     Option<IconSpec>,
   /// `Danger` draws an icon button in the theme's danger color.
   pub style:    ButtonStyle,
   /// Drawn in the accent tint, like a toggle that is on.
   pub active:   bool,
   /// Its icon's 0xAARRGGBB while `active`, in place of the accent tint.
   pub color:    Option<u32>,
   pub disabled: bool,
   /// Rows the button opens as a dropdown instead of sending `press`, from the node's `toggle`
   /// children. Only the GIF picker draws them.
   pub menu:     Vec<MenuEntry>,
}

/// A row in a mounted button's dropdown, sending `toggled` to `tag` when pressed.
#[derive(Clone, Debug)]
pub struct MenuEntry {
   pub label: String,
   pub on:    bool,
   pub tag:   u32,
}

/// A bar filled to `value` (0 to 1), with `start` and `end` under its ends.
#[derive(Clone, Debug)]
pub struct ProgressSpec {
   pub value: f32,
   pub start: String,
   pub end:   String,
}

/// A button on a wasm plugin's user panel. A press reaches
/// [`crate::wasm_button_pressed`] with its `id`.
#[derive(Clone, Debug)]
pub struct PanelButtonSpec {
   pub id:     u64,
   pub label:  String,
   pub icon:   Option<IconSpec>,
   pub active: bool,
}

/// Where a plugin's panels above the account row go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelPlace {
   /// A card of its own.
   #[default]
   Card,
   /// Under the row with the game or stream you share, in its card.
   Activity,
}

/// A wasm plugin's panel above the account row, as the platform draws it.
#[derive(Clone, Debug)]
pub struct PanelSpec {
   /// Drawn square before the title and subtitle.
   pub image:    Option<String>,
   pub title:    String,
   pub subtitle: String,
   pub progress: Option<ProgressSpec>,
   pub buttons:  Vec<PanelButtonSpec>,
   pub place:    PanelPlace,
}

/// A recording's cancellation ID and the wait for its result.
pub type ShortcutWait = (u64, Box<dyn FnOnce() -> Option<ShortcutSpec> + Send>);

pub type ChoiceWait = Box<dyn FnOnce() -> Result<Option<u32>, UiRefusal>>;

/// A choice that can be dismissed while its caller waits off the UI thread.
pub struct OpenChoice {
   pub wait:    ChoiceWait,
   pub dismiss: Box<dyn FnOnce() + Send>,
}

/// Why the platform could not do what a wasm plugin asked.
#[derive(Clone, Copy, Debug)]
pub enum UiRefusal {
   NotOnThisPlatform,
   NotFoundInThisBuild,
   Failed,
}

/// A switch that stays on while any plugin holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tweak {
   HideFriendRequestCount,
   HideMessageRequestCount,
   KeepDmCalls,
   NoAfkMove,
   SaveAvatars,
   FavoriteMedia,
   CollapseChannels,
   /// Open server folders show in a column beside the server rail.
   FolderColumn,
   /// The server rail runs across the window.
   HorizontalServers(RowLook),
   /// Keeps the profile popout's role list drawn whole.
   ExpandProfileRoles,
   /// Role lists start opened, with Discord's toggle under them.
   OpenProfileRoles,
   /// Opens the full profile wherever Discord would show the profile popout.
   AlwaysExpandProfiles,
   StayAfterForward,
   /// Discord's own Delete on a message deletes it without asking.
   NoDeleteConfirm,
   /// A new reply starts with its ping off.
   RepliesWithoutPing,
   /// Stops F1 from opening Discord's help page.
   NoF1,
   /// Pressing a mention of a user Discord has not loaded fetches their
   /// profile.
   OpenUnloadedUsers,
   /// Every reaction added goes out as a super reaction.
   SuperReactions,
   /// The compositor draws the window's titlebar and frame.
   NativeTitlebar,
   NoHaptics,
   SpotifyKeepPlayingInVoice,
   SpotifyKeepActivityWhenIdle,
   /// Discord offers Listen Along on a free Spotify account.
   SpotifyFreeListenAlong,
   UnlockStreamQuality,
   /// Wheel scrolling in the message and DM lists goes GPUI's line height per
   /// line, as Settings does, in place of a fixed 53/3 px. Linux only.
   WheelLineHeight,
   /// A middle press scrolls the box under it toward the pointer until the
   /// next press, or until the button is let go after a drag. x86-64 and
   /// macOS.
   MiddleClickAutoscroll,
   /// New and deleted messages appear and disappear without fading.
   NoAnimationMessageFade,
   /// Typing dots stay still, as while the window isn't focused.
   NoAnimationTypingDots,
   /// Use a member or role's color in an otherwise plain label.
   RoleColors(RoleColorPlace),
   /// Jumping to a message by a blocked, ignored or likely-spam user goes
   /// ahead without the unblock dialog.
   NoUnblockToJump,
   /// In a message box Enter starts a new line and Ctrl+Enter sends.
   CtrlEnterSend,
   /// A GIF chosen in the picker goes into the message box instead of being
   /// sent.
   GifPaste,
   /// A newly opened GIF picker shows the favorites, one step back from the
   /// categories.
   GifPickerFavorites,
   /// Xbox and Epic Games accounts on a profile open their page.
   ConnectionLinks,
   /// The user's own activity card has its buttons, as everyone else's has.
   OwnActivityButtons,
   /// The account panel shows the username, as with the pointer over it.
   AlwaysShowUsername,
   /// Names in the member list have no font, effect or gradient of their own.
   PlainMemberNames,
   HideServerTags,
   /// Build the expanded Shift toolbar on message hover. Windows x64 only.
   ExpandedMessageToolbar,
   /// Only include the foreground account in the Windows taskbar badge.
   ActiveAccountBadge,
   /// A collapsed server folder shows the glyph of an open one, not its
   /// servers' icons.
   PlainFolderIcons,
   /// Server folders open and close as the selection moves.
   Folders(FolderAct),
   /// The message hover bar shows this many quick reactions.
   QuickReactions(u8),
   /// Discord's own sounds play at this percentage of their volume.
   SoundVolume(u8),
   /// The user and stream volume sliders go up to this percentage.
   VolumeBoost(u16),
   /// Discord's own microphone test plays your voice back to you.
   MicLoopback,
   /// The theme's translucent surfaces show opaque, laid over Discord's own
   /// background, even with a backdrop drawing under them.
   SolidSurfaces,
   /// A server's onboarding leaves its welcome cover at once instead of after
   /// 3 seconds.
   NoOnboardingDelay,
   /// Voice channels without the Use Voice Activity permission no longer force
   /// push to talk. Client side only.
   NoPushToTalk,
   /// A message that is one link to an inline image or GIF keeps its text.
   KeepImageLinks,
   /// Relative times round down, so 1.6 years reads "a year ago".
   FloorRelativeTime,
   /// The forward picker lists the current channel among its destinations.
   ForwardToSelf,
   /// The noise suppression popout's Krisp switch turns noise suppression off
   /// in place of falling back to Standard.
   AltKrisp,
   /// Discord's local RPC server never starts, so games and apps can't reach
   /// it. Kept for the next start, since Discord starts it early.
   NoRpc,
   /// Krisp never starts and noise cancellation reads as unsupported. Kept
   /// for the next start, since Discord starts it early.
   BlockKrisp,
   /// The GIF picker's "Search Klipy" line names Tenor.
   GifSearchTenor,
   /// The GIF picker's "Search Klipy" line names Giphy.
   GifSearchGiphy,
   /// The `/` list keeps apps' commands while a reply is open.
   CommandsWhileReplying,
   /// Pinning and unpinning a message skip Discord's confirm dialog.
   BypassPinPrompt,
   /// Opening a blocked user's profile skips the prompt asking whether to view
   /// it.
   SkipBlockedProfilePrompt,
   /// A profile you sent a friend request to offers to cancel it in place of a
   /// disabled Pending button.
   CancelFriendRequest,
   /// Forwarding skips the client's NSFW channel check.
   NoForwardNsfwCheck,
   /// Polls show their vote counts wherever the client asks
   /// `can_show_vote_counts`.
   ShowPollVoteCounts,
   /// The server owner's crown shows in large servers too.
   ForceOwnerCrown,
   /// A channel's permission page opens on its advanced view.
   AdvancedPermissions,
   /// A channel's permission page leaves out the simplified permissions card.
   HideSimplifiedPermissions,
   /// That card folds away under a title of its own, folded at first when
   /// `closed`.
   CollapseSimplifiedPermissions { closed: bool },
   /// Role and permission edits skip the lockout prevention check ("Pretty sure
   /// you don't want to do this").
   NoPermissionLockout,
   /// Channel and permission edits skip the check that keeps a server
   /// compatible with onboarding.
   NoOnboardingRequirements,
   /// Pending friend requests list newest first.
   SortFriendRequests,
   /// Each pending friend request shows the date it arrived.
   FriendRequestDates,
   /// Settings' blocked accounts have a search box, and each blocked or ignored
   /// account a button showing its profile.
   BlockedUserTools,
   /// The client takes the linked Spotify account as Premium, so Listen Along
   /// works on a free one.
   SpotifyPremium,
   /// Copy Message Link copies a discord.com link whichever build (PTB, Canary)
   /// runs.
   NormalizeMessageLinks,
   /// Names show tags for owners, administrators, moderators and the like,
   /// drawn like Discord's BOT and APP tags.
   MoreUserTags,
   /// Joining voice no longer sets the automatic default hang status. One you
   /// pick yourself stays.
   NoDefaultHangStatus,
   /// Muted servers keep their activity badge in the server list.
   MutedServersActivityBadge,
   /// Dialogs open and close without their 300 ms animation.
   NoModalAnimation,
   /// Your own camera preview is not mirrored.
   NoMirroredCamera,
   /// The activity section above the member list is gone.
   RemoveActivitySection,
   /// Profiles show every badge in place of collapsing the rest behind +n.
   ShowAllBadges,
   /// The server list's voice indicator hides when every active voice channel
   /// is muted.
   HideMutedVoiceIndicator,
   /// The server sidebar leaves out the Suggested channels category.
   RemoveChannelSuggestions,
   /// Streams and videos of a call keep playing while Discord is unfocused,
   /// hidden or minimized.
   NeverPausePreviews,
   /// A collapsed category shows none of its channels and threads, unread and
   /// mentioned ones too.
   HideCollapsedChannels,
   /// The channel list keeps the channels a server moved into its Server Guide.
   ShowResourceChannels,
   /// The prompt to adopt a server tag no longer shows.
   NoAdoptTagPrompt,
   /// File attachments show a Download button at their top right.
   RestoreFileDownloadButton,
   /// Role icons show next to names in compact mode.
   ForceRoleIcon,
   /// The header bar has an Account Standing button.
   AccountStandingButton,
   /// No gap between a code block and the text under it.
   FixCodeblockGap,
   /// Pasting a link over selected text pastes the link, not a masked link.
   /// Desktop has no native switch for it: the no-masked-url-paste plugin does
   /// it through the composer `paste` filter.
   NoMaskedUrlPaste,
   /// Discord no longer opens Quests when it starts.
   NoQuestsOnStartup,
   /// The typing bar shows the plain dots, not the typer's custom typing style.
   PlainTypingDots,
   /// Every status is drawn as the filled circle of the online one, in its own
   /// color.
   PlainStatusIcons,
   /// The phone of a status stays when it is idle or do not disturb.
   ColorMobileStatus,
   /// Settings opens without its slide-in animation and delay.
   NoSettingsAnimation,
   /// The message context menu quick reaction row shows this many reactions, 1
   /// to 42.
   MenuQuickReactions(u8),
   /// The image crop tool zooms in this many times, 2 to 16, for avatars,
   /// banners and icons.
   AvatarZoom(u8),
   /// This many accounts can be saved for switching, 0 for any number. No saved
   /// login is dropped, also not once the tweak is let go.
   MaxAccounts(u32),
   StreamCodecs(crate::codecs::Preferences),
   /// Video codecs never encoded, on top of any [`Self::StreamCodecs`].
   StreamCodecsOff(crate::codecs::Disabled),
   /// The message with this id arrives without a sound, a desktop notification
   /// or a taskbar flash. Windows x86-64 only.
   SilenceAlert(u64),
   /// `YouTube` embeds strip the ads from the player's responses. Reaches the
   /// next embed that opens. Android and x86-64 Windows and Linux.
   YoutubeEmbedAds,
   /// A `YouTube` embed the video's owner keeps off other sites reopens on
   /// `youtube-nocookie.com`. x86-64 Windows and Linux only.
   YoutubeEmbedUnblock,
   /// Away this many minutes without input, Discord goes idle; 0 never.
   IdleTimeout(u16),
   /// The bars of a voice message that plays are as tall as each pitch is loud.
   VoiceMessageSpectrum,
   /// The wave of a voice message that plays is a line over its bars.
   VoiceMessageWave,
}

/// What a [`Tweak::Folders`] does to server folders.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FolderAct {
   /// Selecting a server outside every folder, or no server, closes them all.
   CloseOutside,
   /// Pressing Home closes every folder.
   CloseOnHome,
   /// Opening a folder closes the others.
   CloseOthers,
   /// Selecting a server in an open folder closes that folder.
   CloseSelected,
   /// Selecting a server in a closed folder opens that folder.
   ForceOpen,
}

/// How the server rail of [`Tweak::HorizontalServers`] runs across the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct RowLook {
   /// Along the window's bottom edge instead of its top one.
   pub bottom:  bool,
   pub align:   RowAlign,
   /// Home comes first from the right.
   pub reverse: bool,
}

/// Where the servers of a row sit that they do not fill.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum RowAlign {
   /// Where the row begins: its left end, or its right one when reversed.
   #[default]
   Start,
   Center,
   End,
}

/// What follows `horizontal-servers`, like `:bottom:center:reverse`.
impl FromStr for RowLook {
   type Err = ();

   fn from_str(options: &str) -> Result<Self, ()> {
      let mut look = Self::default();
      if options.is_empty() {
         return Ok(look);
      }
      for option in options.strip_prefix(':').ok_or(())?.split(':') {
         match option {
            "bottom" => look.bottom = true,
            "center" => look.align = RowAlign::Center,
            "end" => look.align = RowAlign::End,
            "reverse" => look.reverse = true,
            _ => return Err(()),
         }
      }
      Ok(look)
   }
}

/// The name of [`Tweak::HorizontalServers`] before its [`RowLook`].
const HORIZONTAL_SERVERS: &str = "horizontal-servers";
/// Where [`Tweak::RoleColors`] colors names.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RoleColorPlace {
   /// User mentions in chat and, on Windows, in the message box.
   Mentions,
   /// The headers of roles in the member list.
   MemberList,
   /// People in voice, under their channel.
   VoiceUsers,
   /// The dialog of who reacted to a message.
   Reactors,
   /// The dialog of who voted in a poll.
   PollVoters,
}

/// The name of [`Tweak::QuickReactions`] before its count, like
/// `quick-reactions-5`.
const QUICK_REACTIONS: &str = "quick-reactions-";
const SOUND_VOLUME: &str = "sound-volume-";
const VOLUME_BOOST: &str = "volume-boost-";
/// The name of [`Tweak::MenuQuickReactions`] before its count.
const MENU_QUICK_REACTIONS: &str = "menu-quick-reactions-";
/// The name of [`Tweak::AvatarZoom`] before its number.
const AVATAR_ZOOM: &str = "avatar-zoom-";
/// The name of [`Tweak::MaxAccounts`] before its count.
const MAX_ACCOUNTS: &str = "max-accounts-";
/// The name of [`Tweak::SilenceAlert`] before its message's id.
const SILENCE_ALERT: &str = "silence-alert-";
const IDLE_TIMEOUT: &str = "idle-timeout-";

/// The names wasm plugins take tweaks by, in `tweaks.take`.
impl FromStr for Tweak {
   type Err = ();

   #[expect(clippy::too_many_lines, reason = "one line a name")]
   fn from_str(name: &str) -> Result<Self, ()> {
      Ok(match name {
         "hide-friend-request-count" => Self::HideFriendRequestCount,
         "hide-message-request-count" => Self::HideMessageRequestCount,
         "keep-dm-calls" => Self::KeepDmCalls,
         "no-afk-move" => Self::NoAfkMove,
         "save-avatars" => Self::SaveAvatars,
         "favorite-media" => Self::FavoriteMedia,
         "collapse-channels" => Self::CollapseChannels,
         "folder-column" => Self::FolderColumn,
         "expand-profile-roles" => Self::ExpandProfileRoles,
         "open-profile-roles" => Self::OpenProfileRoles,
         "always-expand-profiles" => Self::AlwaysExpandProfiles,
         "stay-after-forward" => Self::StayAfterForward,
         "no-delete-confirm" => Self::NoDeleteConfirm,
         "replies-without-ping" => Self::RepliesWithoutPing,
         "no-f1" => Self::NoF1,
         "open-unloaded-users" => Self::OpenUnloadedUsers,
         "super-reactions" => Self::SuperReactions,
         "native-titlebar" => Self::NativeTitlebar,
         "no-haptics" => Self::NoHaptics,
         "spotify-keep-playing-in-voice" => Self::SpotifyKeepPlayingInVoice,
         "spotify-keep-activity-when-idle" => Self::SpotifyKeepActivityWhenIdle,
         "spotify-free-listen-along" => Self::SpotifyFreeListenAlong,
         "unlock-stream-quality" => Self::UnlockStreamQuality,
         "youtube-embed-ads" => Self::YoutubeEmbedAds,
         "youtube-embed-unblock" => Self::YoutubeEmbedUnblock,
         "wheel-line-height" => Self::WheelLineHeight,
         "middle-click-autoscroll" => Self::MiddleClickAutoscroll,
         "no-animation-message-fade" => Self::NoAnimationMessageFade,
         // Cindercord's own name for it from before Sunbird had one.
         "no-animation-typing-dots" | "still-typing-dots" => Self::NoAnimationTypingDots,
         "role-color-mentions" => Self::RoleColors(RoleColorPlace::Mentions),
         "role-color-member-list" => Self::RoleColors(RoleColorPlace::MemberList),
         "role-color-voice-users" => Self::RoleColors(RoleColorPlace::VoiceUsers),
         "role-color-reactors" => Self::RoleColors(RoleColorPlace::Reactors),
         "role-color-poll-voters" => Self::RoleColors(RoleColorPlace::PollVoters),
         "mic-loopback" => Self::MicLoopback,
         "no-unblock-to-jump" => Self::NoUnblockToJump,
         "ctrl-enter-send" => Self::CtrlEnterSend,
         "gif-paste" => Self::GifPaste,
         "gif-picker-favorites" => Self::GifPickerFavorites,
         "connection-links" => Self::ConnectionLinks,
         "own-activity-buttons" => Self::OwnActivityButtons,
         "always-show-username" => Self::AlwaysShowUsername,
         "plain-member-names" => Self::PlainMemberNames,
         "hide-server-tags" => Self::HideServerTags,
         "solid-surfaces" => Self::SolidSurfaces,
         "no-onboarding-delay" => Self::NoOnboardingDelay,
         "no-push-to-talk" => Self::NoPushToTalk,
         "keep-image-links" => Self::KeepImageLinks,
         "floor-relative-time" => Self::FloorRelativeTime,
         "forward-to-self" => Self::ForwardToSelf,
         "alt-krisp" => Self::AltKrisp,
         "no-rpc" => Self::NoRpc,
         "block-krisp" => Self::BlockKrisp,
         "gif-search-tenor" => Self::GifSearchTenor,
         "gif-search-giphy" => Self::GifSearchGiphy,
         "commands-while-replying" => Self::CommandsWhileReplying,
         "bypass-pin-prompt" => Self::BypassPinPrompt,
         "skip-blocked-profile-prompt" => Self::SkipBlockedProfilePrompt,
         "cancel-friend-request" => Self::CancelFriendRequest,
         "no-forward-nsfw-check" => Self::NoForwardNsfwCheck,
         "show-poll-vote-counts" => Self::ShowPollVoteCounts,
         "force-owner-crown" => Self::ForceOwnerCrown,
         "advanced-permissions" => Self::AdvancedPermissions,
         "hide-simplified-permissions" => Self::HideSimplifiedPermissions,
         "collapse-simplified-permissions" => Self::CollapseSimplifiedPermissions { closed: false },
         "collapse-simplified-permissions:closed" => {
            Self::CollapseSimplifiedPermissions { closed: true }
         },
         "no-permission-lockout" => Self::NoPermissionLockout,
         "no-onboarding-requirements" => Self::NoOnboardingRequirements,
         "sort-friend-requests" => Self::SortFriendRequests,
         "friend-request-dates" => Self::FriendRequestDates,
         "blocked-user-tools" => Self::BlockedUserTools,
         "spotify-premium" => Self::SpotifyPremium,
         "normalize-message-links" => Self::NormalizeMessageLinks,
         "more-user-tags" => Self::MoreUserTags,
         "no-default-hang-status" => Self::NoDefaultHangStatus,
         "muted-servers-activity-badge" => Self::MutedServersActivityBadge,
         "no-modal-animation" => Self::NoModalAnimation,
         "no-mirrored-camera" => Self::NoMirroredCamera,
         "remove-activity-section" => Self::RemoveActivitySection,
         "show-all-badges" => Self::ShowAllBadges,
         "hide-muted-voice-indicator" => Self::HideMutedVoiceIndicator,
         "remove-channel-suggestions" => Self::RemoveChannelSuggestions,
         "never-pause-previews" => Self::NeverPausePreviews,
         "hide-collapsed-channels" => Self::HideCollapsedChannels,
         "show-resource-channels" => Self::ShowResourceChannels,
         "no-adopt-tag-prompt" => Self::NoAdoptTagPrompt,
         "restore-file-download-button" => Self::RestoreFileDownloadButton,
         "force-role-icon" => Self::ForceRoleIcon,
         "account-standing-button" => Self::AccountStandingButton,
         "fix-codeblock-gap" => Self::FixCodeblockGap,
         "no-masked-url-paste" => Self::NoMaskedUrlPaste,
         "no-quests-on-startup" => Self::NoQuestsOnStartup,
         "plain-typing-dots" => Self::PlainTypingDots,
         "plain-status-icons" => Self::PlainStatusIcons,
         "color-mobile-status" => Self::ColorMobileStatus,
         "no-settings-animation" => Self::NoSettingsAnimation,
         "expanded-message-toolbar" => Self::ExpandedMessageToolbar,
         "active-account-badge" => Self::ActiveAccountBadge,
         "plain-folder-icons" => Self::PlainFolderIcons,
         "folder-close-outside" => Self::Folders(FolderAct::CloseOutside),
         "folder-close-home" => Self::Folders(FolderAct::CloseOnHome),
         "folder-close-others" => Self::Folders(FolderAct::CloseOthers),
         "folder-close-selected" => Self::Folders(FolderAct::CloseSelected),
         "folder-force-open" => Self::Folders(FolderAct::ForceOpen),
         "voice-message-spectrum" => Self::VoiceMessageSpectrum,
         "voice-message-wave" => Self::VoiceMessageWave,
         _ => {
            if let Some(look) = name.strip_prefix(HORIZONTAL_SERVERS) {
               return look.parse().map(Self::HorizontalServers);
            }
            if let Some(names) = name.strip_prefix("stream-codecs-off:") {
               return names.parse().map(Self::StreamCodecsOff);
            }
            if let Some(options) = name.strip_prefix("stream-codecs:") {
               return options.parse().map(Self::StreamCodecs);
            }
            if let Some(percent) = name.strip_prefix(SOUND_VOLUME) {
               return percent.parse().map(Self::SoundVolume).map_err(drop);
            }
            if let Some(percent) = name.strip_prefix(VOLUME_BOOST) {
               return percent.parse().map(Self::VolumeBoost).map_err(drop);
            }
            if let Some(count) = name.strip_prefix(MENU_QUICK_REACTIONS) {
               return count.parse().map(Self::MenuQuickReactions).map_err(drop);
            }
            if let Some(zoom) = name.strip_prefix(AVATAR_ZOOM) {
               return zoom.parse().map(Self::AvatarZoom).map_err(drop);
            }
            if let Some(count) = name.strip_prefix(MAX_ACCOUNTS) {
               return count.parse().map(Self::MaxAccounts).map_err(drop);
            }
            if let Some(message) = name.strip_prefix(SILENCE_ALERT) {
               return message.parse().map(Self::SilenceAlert).map_err(drop);
            }
            if let Some(minutes) = name.strip_prefix(IDLE_TIMEOUT) {
               return minutes.parse().map(Self::IdleTimeout).map_err(drop);
            }
            let count = name.strip_prefix(QUICK_REACTIONS).ok_or(())?;
            return count.parse().map(Self::QuickReactions).map_err(drop);
         },
      })
   }
}

/// What plays in place of one of Discord's bundled sounds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundSource {
   Silence,
   /// The file imported for the sound.
   Imported,
   /// Another bundled sound, by name.
   Bundled(String),
   /// A file kept for the plugin, by id.
   File(String),
}

/// A sound file kept for a plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoundFile {
   pub id:   String,
   pub name: String,
}

/// How a dialog draws markup, from `set-markup-look`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkupLook {
   /// Every line centred, and dates as words that wrap, without their box.
   pub centered: bool,
   pub color:    Option<String>,
   /// Pixels.
   pub size:     Option<u32>,
   pub weight:   Option<u32>,
}

/// Where a wasm plugin's decorator draws, and what an item's id names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Decoration {
   /// Under a message's content, by message id.
   MessageContent,
   /// After a message's timestamp, by message id.
   MessageHeader,
   /// A small mark on a message, by message id: after the author's name
   /// where the message shows one, else beside its text while the pointer is
   /// over the message, or under its content where a row cannot tell the
   /// pointer is over it. Phones draw it after the timestamp, or beside the
   /// text of a message that shows none.
   MessageMark,
   /// The tooltip of the icon on a timed out author, whose text a drawing
   /// replaces, by message id.
   TimeoutTooltip,
   /// A message's body text, which a decorator's tint mixes into, by message
   /// id.
   MessageText,
   /// After a name in the member and DM lists, and after the display name on
   /// phone profiles, by user id.
   MemberName,
   /// After the author's name in message headers, by user id.
   AuthorName,
   /// Before a channel's name, by channel id.
   ChannelStart,
   /// At a channel row's end, by channel id.
   ChannelEnd,
   /// At the end of someone's row under a voice channel, by user id. Desktop
   /// only, like the two after it.
   VoiceUser,
   /// At the top of the card over someone in voice, by user id.
   VoiceCard,
   /// Buttons after Join on an incoming call, by channel id.
   IncomingCall,
   /// A row of a server's tooltip, by server id.
   ServerTooltip,
   /// A titled section on phone profiles, by user id.
   ProfileSection,
   /// Under a message's content like [`Self::MessageContent`], its text
   /// taken as Discord markup in the message's server and channel.
   MessageContentMarkup,
   /// Above a message's content, by message id: each piece's text an earlier
   /// version, drawn dimmed in the body's type with Discord's "(edited)".
   MessageEdits,
   /// A message's row, which a decorator's tint washes, its alpha the share,
   /// by message id.
   MessageRow,
   /// The toolbar over a message, whose own buttons a drawing hides, by
   /// message id.
   MessageToolbar,
   /// A message's pictures, which a drawing turns gray, by message id.
   MessageMedia,
   /// The character count under the message box, by `limit << 32 | length`.
   ComposerCount,
   /// Over the member list, by the open channel's id. Desktop only.
   MemberListTop,
   /// Inside a message's reaction pills, each drawing the piece at its
   /// reaction's index, by message id.
   MessageReactions,
}

/// An icon a decoration draws, filled with `color` (32-bit ARGB). Phones show
/// `uri` as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
   /// SVG sources, one unless it animates.
   pub frames:   Vec<String>,
   pub frame_ms: u32,
   pub color:    Option<u32>,
   pub uri:      Option<String>,
}

/// One run of what a wasm decorator drew. Colors are 32-bit ARGB.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
   /// Position in the plugin's list before empty runs were skipped.
   pub index:  u32,
   pub text:   String,
   pub color:  Option<u32>,
   pub icons:  Vec<Glyph>,
   pub detail: PieceDetail,
}

/// What `decorations` `detail` says of one piece.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct PieceDetail {
   /// Shown while the pointer rests on the piece.
   pub tooltip: Option<String>,
   /// Its icons draw over each other as one glyph, the first at the bottom.
   pub stacked: bool,
   pub italic:  bool,
   /// A theme color's name or `#rrggbb`, over the piece's own color.
   pub color:   Option<String>,
   /// Named to the plugin when a click lands on the piece.
   pub press:   Option<String>,
   /// The profile cards a section's piece shows on, `popout`, `modal` and
   /// `sidebar`, all when absent.
   pub cards:   Option<Vec<String>>,
   /// Addresses of pictures drawn round before its icons, in channel rows.
   pub images:  Vec<String>,
   /// How many percent as opaque its text is, all without one.
   pub opacity: Option<u8>,
}

/// What `decorations` `detail` adds to one drawing.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
#[expect(
   clippy::struct_excessive_bools,
   reason = "each is a switch of its own"
)]
pub struct Detail {
   /// By the drawing's own pieces, in order.
   pub pieces:          Vec<PieceDetail>,
   /// Before the author's name rather than after it.
   pub before:          bool,
   /// After the time in a message's header rather than after the name.
   pub after_time:      bool,
   /// Drawn in place of the person's name.
   pub name:            Option<String>,
   /// In place of their name over a reply to them.
   pub reply_name:      Option<String>,
   /// In place of their name in a mention, its `@` included.
   pub mention_name:    Option<String>,
   /// The color of their name, over their role's.
   pub name_color:      Option<String>,
   /// Leaves out Discord's own tag after the name.
   pub hide_tag:        bool,
   /// How many pixels a message's pictures are blurred by, in place of gray.
   pub blur:            Option<u16>,
   /// Its text draws as a number badge in the first piece's color, on channel
   /// rows.
   pub badge:           bool,
   /// A box around the drawing: theme colors' names or `#rrggbb`.
   pub background:      Option<String>,
   pub border:          Option<String>,
   /// The earlier versions of a `message-edits` drawing as runs of markdown,
   /// for clients that draw markdown there. The pieces hold them as text.
   pub versions:        Vec<Vec<Run>>,
   /// The message's own text as runs, drawn in place of it.
   pub current:         Vec<Run>,
   /// Ids of attachments, and their places among the message's from 0, of
   /// which a `message-media` drawing is about alone. Empty is all pictures.
   pub only:            Vec<u64>,
   /// Draws a `message-content-markup` box as wide as its content.
   pub chip:            Option<Chip>,
   /// How opaque a message's row is, in percent, and under the pointer.
   pub opacity:         Option<[u8; 2]>,
}

/// The sizes of a small box under a message, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(default)]
pub struct Chip {
   /// Of its text and icons.
   pub text:    u8,
   pub icon:    u8,
   /// Between an icon and the text.
   pub gap:     u8,
   /// Above and below, then beside.
   pub padding: [u8; 2],
   /// Between it and the message.
   pub above:   u8,
}

/// A run of markdown in a version of a message.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(default)]
pub struct Run {
   pub text:  String,
   /// A theme color's name or `#rrggbb`, which also washes over its emojis.
   pub color: Option<String>,
}

impl Detail {
   /// Whether it draws anything without a piece or tint.
   #[must_use]
   pub const fn draws(&self) -> bool {
      self.name.is_some()
         || self.reply_name.is_some()
         || self.mention_name.is_some()
         || self.name_color.is_some()
         || self.hide_tag
         || self.opacity.is_some()
         || !self.versions.is_empty()
         || !self.current.is_empty()
   }
}

/// A press on a piece of a registered message decorator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecorationHit {
   pub decorator: u64,
   pub piece:     u32,
}

/// What one wasm decorator drew for one item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rendered {
   pub priority:  i32,
   pub pieces:    Vec<Piece>,
   pub tint:      Option<u32>,
   /// The decorator that drew it, which a click on it is told apart by.
   pub decorator: u64,
   /// The decorator again, when it asked to be pressable. A press reaches
   /// [`crate::wasm_decoration_pressed`].
   pub press:     Option<u64>,
   /// Whether its text draws as Discord's filled tag.
   pub tag:       bool,
   /// Whether it stands for Discord's own owner crown.
   pub crown:     bool,
   /// Its own pieces' part is on them, not here.
   pub detail:    Detail,
}

impl Rendered {
   /// The pieces' text as one run, for places that draw one.
   #[must_use]
   pub fn text(&self) -> String {
      self.pieces.iter().map(|piece| piece.text.as_str()).collect()
   }

   /// The first piece's color, for places that draw one run.
   #[must_use]
   pub fn color(&self) -> Option<u32> {
      self.pieces.iter().find_map(|piece| piece.color)
   }

   pub fn icons(&self) -> impl Iterator<Item = &Glyph> {
      self.pieces.iter().flat_map(|piece| &piece.icons)
   }
}

/// A wasm plugin's decorator, as platforms see it.
#[derive(Clone, Debug)]
pub struct WasmDecorator {
   pub id:         u64,
   pub plugin:     String,
   pub decoration: Decoration,
   pub priority:   i32,
   /// A profile section's heading, empty at other decorations.
   pub title:      String,
}

/// How a DM section orders its channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmSectionOrder {
   Recent,
   Custom,
}

/// A collapsible named section in the desktop Home DM list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmSectionSpec {
   pub id:        String,
   pub name:      String,
   pub color:     Option<u32>,
   pub channels:  Vec<u64>,
   pub collapsed: bool,
   pub order:     DmSectionOrder,
}

/// Custom sections and native-header configuration for the desktop Home DM list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmListLayoutSpec {
   pub sections:               Vec<DmSectionSpec>,
   pub dm_section_collapsible: bool,
   pub dm_section_collapsed:   bool,
}

impl DmListLayoutSpec {
   #[must_use]
   pub fn has_duplicate_section_ids(&self) -> bool {
      let mut seen = std::collections::HashSet::with_capacity(self.sections.len());
      self.sections.iter().any(|section| !seen.insert(&section.id))
   }
}

/// Reorder a custom DM section before or after another section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmSectionMove {
   pub section: String,
   pub target:  String,
   pub after:   bool,
}

/// Move or pin a DM channel into a custom section, or unpin it when `section` is `None`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmChannelMove {
   pub channel: u64,
   pub section: Option<String>,
   pub target:  Option<u64>,
   pub after:   bool,
}

/// Interaction on a DM section header or the native Direct Messages header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DmSectionEvent {
   Toggle(String),
   ContextMenu(String),
   ToggleDmSection,
   MoveSection(DmSectionMove),
   MoveChannel(DmChannelMove),
}

/// A GPUI key name, with its modifiers, or for a global shortcut a key name from
/// the platform's global key hook. Without Ctrl or Alt one only watches: the key
/// still reaches Discord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutSpec {
   pub key:   Arc<str>,
   pub ctrl:  bool,
   pub shift: bool,
   pub alt:   bool,
}

impl ShortcutSpec {
   /// How the keys read on a settings page and as a shortcut setting saves
   /// them, like `Ctrl+Shift+T`.
   #[must_use]
   pub fn label(&self) -> String {
      let mac = cfg!(target_os = "macos");
      let mut parts = Vec::new();
      if self.ctrl {
         parts.push(if mac { "Cmd" } else { "Ctrl" }.to_owned());
      }
      if self.alt {
         parts.push(if mac { "Option" } else { "Alt" }.to_owned());
      }
      if self.shift {
         parts.push("Shift".to_owned());
      }
      let mut chars = self.key.chars();
      parts.push(
         chars
            .next()
            .map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect()),
      );
      parts.join("+")
   }

   /// Reads a [`Self::label`] back in any case, `None` without one key or
   /// without Ctrl or Alt.
   #[must_use]
   pub fn parse(text: &str) -> Option<Self> {
      let (mut ctrl, mut shift, mut alt, mut key) = (false, false, false, None);
      for part in text.split('+') {
         match part.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "cmd" => ctrl = true,
            "alt" | "option" => alt = true,
            "shift" => shift = true,
            "" => return None,
            other => {
               if key.replace(other.to_owned()).is_some() {
                  return None;
               }
            },
         }
      }
      (ctrl || alt).then(|| {
         Some(Self {
            key: key?.into(),
            ctrl,
            shift,
            alt,
         })
      })?
   }
}

/// A wasm plugin's profile tab, as platforms see it.
#[derive(Clone, Debug)]
pub struct WasmTab {
   pub id:       u64,
   pub plugin:   String,
   pub title:    String,
   pub priority: i32,
}

/// Who opened a wasm profile tab.
#[derive(Clone, Copy, Debug)]
pub enum TabOpener {
   /// A click made by this account, `None` while signed out. It does nothing
   /// once another account is in front.
   Click(Option<u64>),
   /// The page being drawn, which waits for the plugin whoever is in front.
   Page,
}

/// How a floating panel opens, beside the [`PageSpec`] it draws.
#[expect(
   clippy::struct_excessive_bools,
   reason = "the flags of the WIT record it carries"
)]
#[derive(Clone, Copy, Debug)]
pub struct FloatingPanelLook {
   /// How wide the card is drawn, and what the plugin bounds that to. None
   /// either way is unbounded.
   pub width:         PanelWidth,
   pub min_width:     Option<f32>,
   pub max_width:     Option<f32>,
   /// Window-relative pixels of its top-left corner, or the host's own
   /// corner without them.
   pub at:            Option<(f32, f32)>,
   pub minimized:     bool,
   /// Whether a press anywhere on it drags it, not only its header.
   pub drag_anywhere: bool,
   /// Which header controls it draws.
   pub minimizable:   bool,
   pub closable:      bool,
   /// Whether a press outside the panel closes it, as its close control does.
   pub close_outside: bool,
   /// How tall its body may grow before it scrolls.
   pub max_height:    PanelHeight,
   /// Its body alone in the middle of the window over a dimmed backdrop, which
   /// a press closes.
   pub overlay:       bool,
   /// How dark that backdrop is, in percent.
   pub dim:           u8,
}

/// How tall a floating panel's body may grow before it scrolls.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PanelHeight {
   /// The host's own cap, just over half the window.
   #[default]
   Standard,
   Fixed(f32),
   /// No cap: as tall as its nodes, which then never scroll.
   Fit,
}

/// How wide a floating panel's card is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PanelWidth {
   /// The host's own width.
   #[default]
   Standard,
   Fixed(f32),
   /// As wide as its widest row, bounded only by `min_width` and `max_width`.
   Fit,
}

/// A wasm plugin's page: its title and the node tree it built.
#[derive(Clone, Debug)]
pub struct PageSpec {
   pub title:  String,
   pub root:   PageNode,
   /// Set when the plugin opened it as a dialog.
   pub dialog: Option<DialogSpec>,
   /// A second tree, drawn in a floating panel's header beside the collapse
   /// and close controls. Other surfaces ignore it.
   pub header: Option<PageNode>,
}

/// What makes a page a dialog.
#[derive(Clone, Debug)]
pub struct DialogSpec {
   pub subtitle: Option<String>,
   pub size:     DialogSize,
   /// Its buttons go in the footer in place of Close.
   pub footer:   Option<PageNode>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogSize {
   Narrow,
   Small,
   Medium,
   Large,
   ExtraLarge,
}

/// One node of a page. `key` names it in [`PageEvent`]s.
#[derive(Clone, Debug)]
pub struct PageNode {
   pub key:      u32,
   pub kind:     PageKind,
   pub children: Vec<Self>,
   pub extras:   NodeExtras,
}

/// What a plugin set on a node past its kind, each with a function of its own.
#[derive(Clone, Debug, Default, PartialEq)]
#[expect(clippy::struct_excessive_bools, reason = "each is a switch of its own")]
pub struct NodeExtras {
   /// Shown over the node while the pointer is on it.
   pub tooltip:         Option<String>,
   /// Underlines a label while the pointer is on it.
   pub hover_underline: bool,
   /// The theme variable or `#rrggbb` an icon is drawn in.
   pub icon_color:      Option<String>,
   /// A box's shadows, the first on top.
   pub shadows:         Vec<BoxShadow>,
   /// Enter in an input reports [`PageEvent::Submitted`].
   pub submits:         bool,
   /// Escape in an input reports [`PageEvent::Escaped`].
   pub escapes:         bool,
   /// A link pasted over text picked in an input makes a masked link of it.
   pub masks_links:     bool,
   /// A slider only stops on its marks. Settings pages set it.
   pub sticks:          bool,
   /// Lies over the box it is in.
   pub layer:           Option<Layer>,
   /// Shown while the pointer is over the node it is in.
   pub hover_shown:     bool,
   pub motion:          Option<Motion>,
   /// How a slider is drawn in place of Discord's.
   pub bar:             Option<SliderBar>,
   /// The corners of an image.
   pub image_radius:    Option<f32>,
   /// How near its end a scrolling box reports [`PageEvent::Pressed`].
   pub scroll_end:      Option<f32>,
   /// The theme variable or `#rrggbb` the text and icons in a box, or a label
   /// or an icon, are drawn in while the pointer is on it.
   pub hover_color:     Option<String>,
   /// The color of the line under a label or all text in a box.
   pub underline:       Option<String>,
   /// How a box opens and closes.
   pub reveal:          Option<Reveal>,
}

impl NodeExtras {
   pub const NONE: Self = Self {
      tooltip:         None,
      hover_underline: false,
      icon_color:      None,
      shadows:         Vec::new(),
      submits:         false,
      escapes:         false,
      masks_links:     false,
      sticks:          false,
      layer:           None,
      hover_shown:     false,
      motion:          None,
      bar:             None,
      image_radius:    None,
      scroll_end:      None,
      hover_color:     None,
      underline:       None,
      reveal:          None,
   };
}

/// Where a node lies over the box it is in, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Layer {
   /// From the top, right, bottom and left edges.
   pub inset:  [Option<f32>; 4],
   /// Over the whole page, reporting a press outside it as
   /// [`PageEvent::Escaped`].
   pub floats: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionKind {
   Scale,
   Rotate,
   ShiftX,
   ShiftY,
}

/// A node's looped motion, as CSS's `@keyframes` describe one.
#[derive(Clone, Debug, PartialEq)]
pub struct Motion {
   pub kind:     MotionKind,
   /// How far into the loop, from 0 to 1, and what it is at there.
   pub frames:   Vec<(f32, f32)>,
   pub ms:       u32,
   pub delay_ms: u32,
   /// The point it turns around, as shares of its size.
   pub around:   (f32, f32),
}

impl Motion {
   /// Whether the frames are in order over the whole loop and every number is
   /// one a drawing can take.
   #[must_use]
   pub fn is_valid(&self) -> bool {
      const MOST_FRAMES: usize = 64;
      const FARTHEST: f32 = 1000.0;
      let ends = (self.frames.first(), self.frames.last());
      (2..=MOST_FRAMES).contains(&self.frames.len())
         && self.ms > 0
         && matches!(ends, (Some((0.0, _)), Some((1.0, _))))
         && self.frames.is_sorted_by(|one, two| one.0 <= two.0)
         && self
            .frames
            .iter()
            .all(|(_, value)| value.is_finite() && value.abs() <= FARTHEST)
         && (self.kind != MotionKind::Scale || self.frames.iter().all(|(_, value)| *value >= 0.0))
         && (0.0..=1.0).contains(&self.around.0)
         && (0.0..=1.0).contains(&self.around.1)
   }

   /// What it is at `now` milliseconds after any fixed moment, eased as CSS's
   /// `ease-in-out` between two frames.
   #[must_use]
   pub fn at(&self, now: u64) -> f32 {
      let ms = u64::from(self.ms.max(1));
      let into = (now + ms - u64::from(self.delay_ms) % ms) % ms;
      #[expect(clippy::cast_precision_loss, reason = "a loop is far shorter than f32 counts to")]
      let share = into as f32 / ms as f32;
      let after = self.frames.partition_point(|(at, _)| *at <= share);
      let Some(&(to_at, to)) = self.frames.get(after) else {
         return self.frames.last().map_or(0.0, |(_, value)| *value);
      };
      let Some(&(from_at, from)) = after.checked_sub(1).and_then(|at| self.frames.get(at)) else {
         return to;
      };
      let span = to_at - from_at;
      if span <= 0.0 {
         return to;
      }
      (to - from).mul_add(ease_in_out((share - from_at) / span), from)
   }
}

/// CSS's `ease-in-out`, `cubic-bezier(0.42, 0, 0.58, 1)`, `x` of the way in.
fn ease_in_out(x: f32) -> f32 {
   let curve = |t: f32, one: f32, two: f32| {
      let left = 1.0 - t;
      t.mul_add(t * t, 3.0 * left * t * left.mul_add(one, t * two))
   };
   let (mut low, mut high) = (0.0, 1.0);
   for _ in 0..16 {
      let t = f32::midpoint(low, high);
      if curve(t, 0.42, 0.58) < x {
         low = t;
      } else {
         high = t;
      }
   }
   curve(f32::midpoint(low, high), 0.0, 1.0)
}

/// How a slider is drawn as a thin bar. Colors are as in a [`BoxStyle`].
#[derive(Clone, Debug, PartialEq)]
pub struct SliderBar {
   pub height:      f32,
   pub fill:        String,
   pub hover_fill:  String,
   pub track:       String,
   pub thumb:       f32,
   pub thumb_color: String,
}

/// A box that opens and closes in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reveal {
   pub open:   bool,
   /// About how high it is open, in pixels.
   pub height: u32,
   pub ms:     u32,
}

/// Where in a box of Discord's a plugin's nodes go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BoxSide {
   /// Before what it holds.
   Start,
   /// After that.
   #[default]
   End,
   /// In its place.
   Replace,
   /// Out of the box, right after it.
   After,
   /// Over the row the box is in, the last of what holds that but for
   /// [`BoxPlace::below`].
   Above,
}

impl BoxSide {
   /// Whether the nodes go out of the box, not in it.
   #[must_use]
   pub const fn is_outside(self) -> bool {
      matches!(self, Self::After | Self::Above)
   }
}

/// The box of Discord's a page's nodes are drawn in, from the JSON
/// `mount-in-box` takes.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BoxPlace {
   /// Its name, or with a `*` at the end how it starts.
   pub on:         String,
   /// The same of a box it is in.
   pub under:      Option<String>,
   /// Numbers of which one has to be in or beside those names.
   pub ids:        Option<Vec<String>>,
   /// Those of which none may be.
   pub without:    Vec<String>,
   pub side:       BoxSide,
   /// How many boxes come after the row, for [`BoxSide::Above`].
   pub below:      u8,
   /// Has the box wrap, with the nodes on a line of their own.
   pub wrap:       bool,
   /// Above the nodes, and to their left.
   pub margin:     [f32; 2],
   /// How high the box gets before it scrolls.
   pub max_height: Option<f32>,
}

impl BoxPlace {
   /// A pattern for whole families of names takes at least this much of them.
   const SHORTEST: usize = 4;

   /// What `json` says, or `None` when no box can be looked for by it.
   #[must_use]
   pub fn parse(json: &str) -> Option<Self> {
      let place = serde_json::from_str::<Self>(json).ok()?;
      let narrow = |pattern: &str| {
         let start = pattern.strip_suffix('*').unwrap_or(pattern);
         start.len() >= Self::SHORTEST && !start.contains('*')
      };
      let ids = place.ids.iter().flatten().chain(&place.without);
      let valid = narrow(&place.on)
         && place.under.as_deref().is_none_or(narrow)
         && ids.into_iter().all(|id| id.parse::<u64>().is_ok())
         && place.margin.iter().all(|px| (-512.0..=512.0).contains(px))
         && place.max_height.is_none_or(|px| (1.0..=4096.0).contains(&px));
      valid.then_some(place)
   }
}

/// One of a box's shadows, as CSS's `box-shadow` takes one, in pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct BoxShadow {
   pub x:      f32,
   pub y:      f32,
   pub blur:   f32,
   pub spread: f32,
   /// As in a [`BoxStyle`].
   pub color:  String,
   pub inset:  bool,
}

/// One entry of a select.
#[derive(Clone, Debug)]
pub struct SelectEntry {
   pub value: String,
   pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
   None,
   Xs,
   Sm,
   Md,
   Lg,
   Xl,
}

impl Space {
   /// In logical pixels, Discord's spacing scale.
   #[must_use]
   pub const fn px(self) -> f32 {
      match self {
         Self::None => 0.0,
         Self::Xs => 4.0,
         Self::Sm => 8.0,
         Self::Md => 12.0,
         Self::Lg => 16.0,
         Self::Xl => 24.0,
      }
   }
}

/// What a [`BoxStyle`] changes to under the pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct BoxHover {
   pub background: Option<String>,
   pub border:     Option<String>,
   pub opacity:    f32,
}

/// How a [`PageKind::Box`] is drawn: lengths in points, colors by the name
/// of Discord's theme variable.
#[derive(Clone, Debug, PartialEq)]
#[expect(clippy::struct_excessive_bools, reason = "each is its own CSS property")]
pub struct BoxStyle {
   pub row:          bool,
   pub gap:          u32,
   pub align:        Align,
   pub justify:      Justify,
   pub wrap:         bool,
   /// As wide as the parent, before `width`.
   pub fill:         bool,
   pub width:        Option<u32>,
   pub min_width:    Option<u32>,
   pub max_width:    Option<u32>,
   pub height:       Option<u32>,
   /// Left and right, then above and below.
   pub padding:      (u32, u32),
   /// Above, then below.
   pub margin:       (u32, u32),
   pub background:   Option<String>,
   pub border:       Option<String>,
   pub border_width: u32,
   pub radius:       u32,
   pub opacity:      f32,
   pub hover:        Option<BoxHover>,
   pub pressable:    bool,
}

/// The text of a [`PageKind::Label`].
#[derive(Clone, Debug, PartialEq)]
pub struct LabelStyle {
   /// Grows with the user's chat text size.
   pub chat:    bool,
   pub text:    String,
   pub size:    u32,
   pub weight:  u32,
   pub color:   Option<String>,
   pub opacity: f32,
   /// One line, cut off where it doesn't fit.
   pub clip:    bool,
   /// The font family it is drawn in, Discord's own without one.
   pub font:    Option<String>,
   pub lines:   Option<LabelLines>,
}

/// How many lines a label may take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabelLines {
   pub most:   u32,
   /// How tall one is, by the label's size.
   pub height: f32,
   /// How wide one is, in pixels.
   pub width:  u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
   Start,
   Center,
   End,
   Between,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
   Start,
   Center,
   End,
   Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextStyle {
   Body,
   Muted,
   Heading,
   Label,
   Code { highlight: bool },
}

/// Whether a track's span and its count of steps stay inside a float, taken
/// in f64 because both overflow in f32 while the bounds are finite: a span
/// wider than `f32::MAX` divides every fraction by infinity, and a step that
/// fine snaps every value to one end.
pub fn divides(min: f32, max: f32, step: f32) -> bool {
   let span = f64::from(max) - f64::from(min);
   span <= f64::from(f32::MAX) && (step <= 0.0 || span / f64::from(step) <= f64::from(f32::MAX))
}

/// Whether a track the platform draws itself can reach both of its bounds
/// in steps of `step` (zero for none).
///
/// It [`divides`], and its span is a whole number of steps whose last lands
/// on `max` as a float does (0 to 7 by 3 ends at 6), or rounds past it, which
/// a track clamps (-1 to 0 by 0.1 ends at 1.5e-8). The count is let off by a
/// millionth of itself, as 0.1 does not divide 1 exactly in a float.
#[must_use]
#[expect(
   clippy::cast_possible_truncation,
   reason = "the track reports its top in f32, so that is where it has to equal max"
)]
pub fn steps_fit(min: f32, max: f32, step: f32) -> bool {
   /// How far a step count may fall off a whole number, per step.
   const SLACK: f64 = 1.0e-6;
   if !divides(min, max, step) {
      return false;
   }
   if step <= 0.0 {
      return true;
   }
   let steps = (f64::from(max) - f64::from(min)) / f64::from(step);
   let whole = steps.round();
   whole >= 1.0
      && (steps - whole).abs() <= SLACK * whole
      && f64::mul_add(whole, f64::from(step), f64::from(min)) as f32 >= max
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonStyle {
   Primary,
   Secondary,
   Ghost,
   Pill,
   Icon,
   Danger,
}

#[derive(Clone, Debug)]
pub enum PageKind {
   Row {
      gap:   Space,
      align: Align,
      wrap:  bool,
   },
   Column {
      gap:   Space,
      align: Align,
   },
   Text {
      text:  String,
      style: TextStyle,
      /// 0xRRGGBB.
      color: Option<u32>,
   },
   Button {
      label:    String,
      icon:     Option<IconSpec>,
      style:    ButtonStyle,
      active:   bool,
      disabled: bool,
   },
   Input {
      text:        String,
      placeholder: String,
      search:      bool,
      multiline:   bool,
      /// Bumped each time the plugin sets the text, so a drawn box takes it.
      set:         u32,
      /// Bumped each time the plugin asks for the text cursor in it.
      focus:       u32,
   },
   Scroll {
      max_height: Option<u32>,
      columns:    u8,
   },
   Image {
      url:    String,
      width:  u32,
      height: u32,
   },
   Icon {
      icon:  IconSpec,
      /// 0xAARRGGBB, or the muted text color.
      color: Option<u32>,
   },
   Toggle {
      label: String,
      on:    bool,
   },
   Divider,
   /// Picks report [`PageEvent::Typed`] with the entry's value.
   Select {
      entries:  Vec<SelectEntry>,
      selected: Option<String>,
      /// The words shown while nothing is picked, on one with a text box that
      /// narrows its entries.
      search:   Option<String>,
   },
   /// Discord's segmented control. Picks report [`PageEvent::Typed`] like a
   /// select.
   Segmented {
      entries:  Vec<SelectEntry>,
      selected: Option<String>,
   },
   /// Discord's progress bar, `value` from 0 to 1, `label` for screen readers.
   Progress {
      value: f32,
      label: String,
   },
   /// Discord's slider over `min..=max` in `step`s, at `value`. A drag
   /// reports [`PageEvent::Typed`] with the value as a decimal.
   Slider {
      min:   f32,
      max:   f32,
      step:  f32,
      value: f32,
      marks: Vec<SliderMark>,
   },
   /// Two thumbs on one track over `min..=max` in `step`s, the low end kept
   /// under the high one. A drag reports [`PageEvent::Dragged`]. Drawn by the
   /// platform itself, so it carries no marks.
   Range {
      min:  f32,
      max:  f32,
      step: f32,
      low:  f32,
      high: f32,
   },
   /// A radio group. Picks report [`PageEvent::Typed`] like a select.
   Radio {
      entries:  Vec<SelectEntry>,
      selected: Option<String>,
   },
   /// A checkbox and its label. Clicks report [`PageEvent::Toggled`].
   Checkbox {
      label:   String,
      checked: bool,
   },
   /// Discord's text badge, filled with `color` (0xRRGGBB) or the theme's.
   Badge {
      text:  String,
      color: Option<u32>,
   },
   /// Plugin-set colors carry a revision so queued picks cannot overwrite a
   /// reset.
   ColorPicker {
      color:    u32,
      revision: u64,
   },
   ColorSwatches {
      color:    u32,
      default:  u32,
      presets:  Vec<u32>,
      revision: u64,
   },
   /// Discord markup drawn like a message.
   Markup {
      text: String,
      look: MarkupLook,
   },
   /// Markup at the size of a message's own text, all of it in `color` when
   /// there is one, and `note` small after its last word.
   MessageText {
      text:  String,
      color: Option<String>,
      note:  Option<String>,
   },
   /// Markdown at the size of a message's own text, run by run.
   VersionText { runs: Vec<Run> },
   /// The first child with its siblings floating over it on hover.
   HoverRow,
   /// The first child in a column `width` wide with the others beside it, each
   /// side at most `height` tall and scrolling on its own.
   Panes {
      width:  u32,
      height: u32,
   },
   /// The first child, whose right click menu lists the others.
   ContextMenu,
   /// The first child, whose left click menu lists the others.
   ClickMenu,
   /// The picture at `url`, round and `size` points wide.
   Avatar {
      url:  String,
      size: u32,
   },
   /// [`PageKind::Image`] with a tick in its corner.
   PickedImage {
      url:    String,
      width:  u32,
      height: u32,
   },
   /// A styled container around the children.
   Box(Box<BoxStyle>),
   Label(LabelStyle),
   /// Text tabs, the picked one underlined. Picks report [`PageEvent::Typed`]
   /// like a select.
   Tabs {
      entries:  Vec<SelectEntry>,
      selected: Option<String>,
   },
   /// Text tabs spread over the width on a line under all of them.
   TabBar {
      entries:  Vec<SelectEntry>,
      selected: Option<String>,
   },
   /// Discord's icon for server `guild`, `size` points or the next smaller
   /// size Discord has.
   ServerIcon {
      guild: u64,
      size:  u32,
   },
}

/// A tick under a [`PageKind::Slider`].
#[derive(Clone, Debug, PartialEq)]
pub struct SliderMark {
   pub value: f32,
   pub label: Option<String>,
}

/// A page control a platform draws only where it can: most are the client's
/// own component, so a platform offers them where it has that component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageControl {
   Segmented,
   Progress,
   Slider,
   Range,
   Radio,
   Checkbox,
   Badge,
   ColorPicker,
   ColorSwatches,
   Markup,
   HoverRow,
   Panes,
   ContextMenu,
   ClickMenu,
   Avatar,
   Box,
   Label,
   ServerIcon,
   Tabs,
   /// [`NodeExtras::tooltip`].
   Tooltip,
   /// [`NodeExtras::hover_underline`].
   HoverUnderline,
   /// [`NodeExtras::submits`] and [`NodeExtras::escapes`].
   InputKeys,
   /// [`NodeExtras::masks_links`].
   LinkPaste,
   /// [`NodeExtras::layer`].
   Layer,
   /// A [`Layer`] that floats.
   Floating,
   /// [`NodeExtras::hover_shown`].
   HoverShown,
   /// [`NodeExtras::motion`].
   Motion,
   /// [`NodeExtras::bar`].
   SliderBar,
   /// [`NodeExtras::scroll_end`].
   ScrollEnd,
}

/// What the user did on a wasm plugin's page.
#[derive(Clone, Debug)]
pub enum PageEvent {
   Pressed(u32),
   Toggled(u32, bool),
   Typed(u32, String),
   Picked {
      node:     u32,
      color:    u32,
      revision: u64,
   },
   /// A range's pair in its own units, with the scale the drag was drawn on,
   /// so a drag on a scale the plugin has since replaced is dropped.
   Dragged {
      node:  u32,
      low:   f32,
      high:  f32,
      scale: [u32; 3],
   },
   Dismissed,
   /// Enter in an input that [`NodeExtras::submits`], with its text.
   Submitted(u32, String),
   /// Escape in an input that [`NodeExtras::escapes`].
   Escaped(u32),
}

/// A row in a menu or a picker.
#[derive(Clone, Debug)]
pub struct ChoiceSpec {
   pub label:  String,
   pub icon:   Option<IconSpec>,
   pub danger: bool,
}

impl ChoiceSpec {
   /// A row without an icon.
   #[must_use]
   pub fn new(label: &str, danger: bool) -> Self {
      Self {
         label: label.to_owned(),
         icon: None,
         danger,
      }
   }
}

/// Which context menu a plugin's row belongs in. Every menu but the
/// message one is Desktop only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuTarget {
   /// The message menu, which every platform has.
   Message,
   /// A person, wherever one is right clicked.
   User,
   /// A channel in the server's channel list.
   Channel,
   /// A server in the server list.
   Guild,
   /// The toolbar over a hovered message, where a row is a button.
   MessageToolbar,
   /// The box a message is edited in, where a row is a button.
   EditBox,
   /// A server folder in the server list.
   Folder,
   /// The menu where you set your status, on yourself.
   Status,
   /// The menu of the message box's `+` button, on the open channel.
   Attach,
}

/// Which side of one of Discord's own menu rows a plugin's row goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuSide {
   Before,
   After,
   /// At the end of the group the row is in.
   With,
}

/// A wasm plugin's row in a context menu.
#[derive(Clone, Debug)]
pub struct WasmAction {
   pub id:          u64,
   pub plugin:      String,
   pub row:         ChoiceSpec,
   pub priority:    i32,
   /// Shown only where [`crate::wasm_action_asked`] (or, for the other
   /// menus, [`crate::wasm_menu_asked`]) answers `Some(true)`.
   pub conditional: bool,
   /// A submenu on Desktop.
   pub children:    Vec<ChoiceSpec>,
   /// Which menu it sits in.
   pub target:      MenuTarget,
}

/// A wasm plugin's row in the menu a GIF in the GIF picker opens.
#[derive(Clone, Debug)]
pub struct WasmGifAction {
   pub id:     u64,
   pub plugin: String,
   pub row:    ChoiceSpec,
}

/// A wasm or JS plugin's button in the message hover bar. Pressing it
/// reaches [`crate::wasm_action_press`] with no child, and a conditional
/// one asks [`crate::wasm_action_asked`].
#[derive(Clone, Debug)]
pub struct WasmHoverButton {
   pub id:          u64,
   pub plugin:      String,
   /// The label is the tooltip.
   pub row:         ChoiceSpec,
   pub priority:    i32,
   pub conditional: bool,
}

/// A wave 2 host surface (`wit/surfaces.wit`): an area of named operations
/// and events whose arguments and payloads are JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
   /// The message box: draft, keys, paste, popups, autocomplete (B7).
   Composer,
   /// Profile sections, tabs, buttons, nickname icons, badges, roles (B4).
   Profile,
   /// The context menus wave 1 lacked: images, links, threads... (B5).
   Menus,
   /// The theme backdrop: wallpaper, material (B9b).
   Backdrop,
   /// Presence, identify properties, voice state, member requests (B10).
   Presence,
   /// Plugin settings, presets, installs and the store pages (B11).
   PluginStore,
   /// Sound playback and the microphone (B12).
   Audio,
   /// Settings pages, the settings header and channel settings (B15).
   SettingsPages,
   /// The avatars of who reacted, in a message's reactions.
   Reactions,
   /// What is drawn in place of a message's text.
   MessageBody,
   /// What a decorator's drawing says past its text, color and icons.
   Decorations,
   /// The running games Discord detects.
   Games,
   /// Toasts, notifications and the bar at the top of the window.
   Notices,
   /// Input anywhere in the client's windows.
   Window,
}

impl Surface {
   pub const ALL: [Self; 14] = [
      Self::Composer,
      Self::Profile,
      Self::Menus,
      Self::Backdrop,
      Self::Presence,
      Self::PluginStore,
      Self::Audio,
      Self::SettingsPages,
      Self::Reactions,
      Self::MessageBody,
      Self::Decorations,
      Self::Games,
      Self::Notices,
      Self::Window,
   ];

   /// The area name plugins pass.
   #[must_use]
   pub const fn name(self) -> &'static str {
      match self {
         Self::Composer => "composer",
         Self::Profile => "profile",
         Self::Menus => "menus",
         Self::Backdrop => "backdrop",
         Self::Presence => "presence",
         Self::PluginStore => "plugin-store",
         Self::Audio => "audio",
         Self::SettingsPages => "settings-pages",
         Self::Reactions => "reactions",
         Self::MessageBody => "message-body",
         Self::Decorations => "decorations",
         Self::Games => "games",
         Self::Notices => "notices",
         Self::Window => "window",
      }
   }

   /// The permission every call and listener of the area needs, past the
   /// `surfaces` import itself.
   #[must_use]
   pub const fn needs(self) -> Option<Permission> {
      match self {
         Self::Presence | Self::PluginStore => Some(Permission::Hooks),
         Self::Composer
         | Self::Profile
         | Self::Menus
         | Self::Backdrop
         | Self::Audio
         | Self::SettingsPages
         | Self::Reactions
         | Self::MessageBody
         | Self::Decorations
         | Self::Games
         | Self::Notices
         | Self::Window => None,
      }
   }

   /// [`Self::needs`] for operation or event `what`. Asking the server for
   /// members brings what the gateway does, resending the voice state is for
   /// the hooks that change it, and leaving idle changes nothing a pointer
   /// move wouldn't.
   #[must_use]
   pub fn needs_for(self, what: &str) -> Option<Permission> {
      match (self, what) {
         (Self::Presence, "request-members" | "members-chunk") => Some(Permission::Gateway),
         (Self::Presence, "set-voice-state") => Some(Permission::GatewaySend),
         // Saved to the account, like its status.
         (Self::Window, "set-theme") => Some(Permission::DiscordWrite),
         // What the user attached, off this computer.
         (Self::Composer, "sending-files" | "read-file") => Some(Permission::Files),
         // Of the store only what each plugin chose to give out, and its own
         // entries.
         (Self::Presence, "exit-idle" | "idle-return")
         | (
            Self::PluginStore,
            "share" | "shared" | "shared-changed" | "set-toolbox" | "toolbox-press",
         ) => None,
         _ => self.needs(),
      }
   }

   /// The permission operation `op` needs for its JSON `args` on top of
   /// [`Self::needs`]: a sound or wallpaper read from a web address or a file
   /// on this computer needs `http`, as the `http` and `files` imports do.
   #[must_use]
   pub fn op_needs(self, op: &str, args: &str) -> Option<Permission> {
      let reaches_out = |value: Option<&serde_json::Value>| {
         value
            .and_then(serde_json::Value::as_str)
            .is_some_and(|source| !source.trim_start().starts_with("data:"))
      };
      let args = serde_json::from_str::<serde_json::Value>(args).ok()?;
      let needs = match (self, op) {
         (Self::Audio, "play") => {
            args.get("file").is_some_and(|file| !file.is_null()) || reaches_out(args.get("url"))
         },
         (Self::Backdrop, "set-wallpaper") => reaches_out(args.get("source")),
         (Self::Profile, "picture") => reaches_out(args.get("url")),
         _ => false,
      };
      needs.then_some(Permission::Http)
   }
}

impl FromStr for Surface {
   type Err = ();

   fn from_str(name: &str) -> Result<Self, ()> {
      Self::ALL
         .into_iter()
         .find(|area| area.name() == name)
         .ok_or(())
   }
}

/// Why a surface call or listener was refused. Mirrors `ui-error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceError {
   NotOnThisPlatform,
   NotFoundInThisBuild,
   /// A permission or host grant the plugin lacks.
   Refused,
   Failed,
   /// Arguments or options the operation can't use.
   Invalid,
}

impl From<UiRefusal> for SurfaceError {
   fn from(refusal: UiRefusal) -> Self {
      match refusal {
         UiRefusal::NotOnThisPlatform => Self::NotOnThisPlatform,
         UiRefusal::NotFoundInThisBuild => Self::NotFoundInThisBuild,
         UiRefusal::Failed => Self::Failed,
      }
   }
}

/// One `surfaces.call`: operation `op` of `area` with JSON `args`, already
/// checked to parse and to be allowed for `plugin`.
#[derive(Clone, Copy, Debug)]
pub struct SurfaceCall<'a> {
   pub plugin: &'a str,
   pub area:   Surface,
   pub op:     &'a str,
   pub args:   &'a str,
}

/// Who answers a surface listener's events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceOwner {
   /// A wasm plugin: [`crate::wasm_surface_filter`] and
   /// [`crate::wasm_surface_event`].
   Wasm,
   /// A JS plugin's `phoenix.surfaces.on` handler, which the platform runs.
   Js,
}

/// One `surfaces.listen` (or `phoenix.surfaces.on`) registration.
#[derive(Clone, Debug)]
pub struct SurfaceListener {
   /// From [`crate::next_surface_id`], unique across owners.
   pub id:      u64,
   pub plugin:  String,
   pub area:    Surface,
   pub kind:    String,
   /// JSON, `null` for none.
   pub options: String,
   pub owner:   SurfaceOwner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
   Image,
   Video,
}

/// An emoji drawn by [`Platform::draw_emoji`]: a square PNG, how wide it is and
/// how far under its top the baseline is, as shares of the font's size.
#[derive(Clone, Debug, PartialEq)]
pub struct EmojiPicture {
   pub png:      Vec<u8>,
   pub width:    f32,
   pub baseline: f32,
}

/// One picture or video for [`Platform::open_media`].
#[derive(Clone, Debug)]
pub struct MediaItem {
   pub url:    String,
   pub kind:   MediaKind,
   pub width:  Option<u32>,
   pub height: Option<u32>,
}

/// A wasm plugin's button on the images and videos in messages.
#[derive(Clone, Debug)]
pub struct WasmMediaAction {
   pub id:     u64,
   pub plugin: String,
   pub row:    ChoiceSpec,
}

/// The GIF a picker menu row was pressed on.
#[derive(Clone, Debug)]
pub struct PickedGif {
   /// What sending it posts, like a Tenor page.
   pub url:    String,
   /// The animated picture the picker draws, when the platform saw it drawn.
   pub src:    Option<String>,
   pub width:  u32,
   pub height: u32,
}

/// A row in the message box's `:` autocomplete.
#[derive(Clone, Debug)]
pub struct Completion {
   /// What the text after `:` matches by prefix, like `jolly`.
   pub name:   String,
   /// What picking it puts in the message box, like `:jolly:`.
   pub insert: String,
}

/// A wasm plugin's rows in the message box's `:` autocomplete.
#[derive(Clone, Debug)]
pub struct WasmCompletions {
   pub id:     u64,
   pub plugin: String,
   pub rows:   Vec<Completion>,
}

/// Messages a wasm plugin folds into one row for each run of them, by the
/// texts that row has for one message and for more, `{count}` in them.
#[derive(Clone, Debug)]
pub struct MessageFold {
   pub id:    u64,
   pub one:   String,
   pub other: String,
}

/// Why a plugin's secret could not be read or kept.
#[derive(Clone, Debug, flub::Error)]
pub enum SecretError {
   #[error("this system keeps no secrets for plugins yet")]
   NotOnThisPlatform,
   #[error("{0}")]
   Failed(String),
}

/// Why a theme or font change did not happen.
#[derive(Clone, Debug)]
pub enum LookError {
   NotOnThisPlatform,
   Failed(String),
}

/// A `.theme.css` or `.theme.json` file in the themes folder.
#[derive(Clone, Debug)]
pub struct ThemeInfo {
   pub file:        String,
   pub name:        String,
   pub description: Option<String>,
   pub author:      Option<String>,
}

/// Colors, fonts or message timestamps a wasm plugin sets, taken back by the
/// id it set them with.
#[derive(Clone, Debug)]
pub enum Look {
   ThemeFile(String),
   ThemeCss(String),
   /// Element rules over whatever theme shows, which stays.
   ElementRules(String),
   Fonts { main: String, mono: String },
   Timestamps(crate::timestamps::Timestamps),
}

/// A picker under the message box whose presses plugins take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picker {
   Emoji,
   Sticker,
}

/// What a double tap on a message starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
   Reply,
   Edit,
}

/// Keyboard state captured before dispatching a desktop double click.
#[derive(Clone, Copy, Debug, Default)]
pub struct TapModifiers {
   pub ctrl:  bool,
   pub shift: bool,
}

/// The lens over the media viewer's picture while it is pressed, as each
/// press starts it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageLens {
   /// How many times as large the lens shows the picture, from 1 to 50.
   pub zoom:     f64,
   /// The lens across, in pixels, from 50 to 1000.
   pub size:     f64,
   /// Zoom per wheel notch (0.1 to 5). Shift changes the size by 100 times this value.
   pub speed:    f64,
   /// Turning the wheel up adds.
   pub inverted: bool,
   pub square:   bool,
   /// Shows the picture's pixels unsmoothed.
   pub nearest:  bool,
}

/// Keys held down in Discord's window, as a click on a message saw them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "each field is one key")]
pub struct HeldKeys {
   pub backspace: bool,
   pub shift:     bool,
   pub ctrl:      bool,
   pub alt:       bool,
}

/// What a phone draws in place of gg sans.
#[derive(Clone, Copy, Debug)]
pub enum Face {
   Discord,
   System,
   Imported,
}

/// A hold a platform handed out, which it takes back by the same value.
#[derive(Clone, Copy, Debug)]
pub enum Holding {
   StreamCodecs(u64),
   Tweak(u64),
   Hidden(u64),
}

/// The composer a button was pressed in. Mobile also checks the mirrored input
/// because a new channel can replace the box before a plugin responds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComposerTarget {
   pub channel: u64,
   pub input:   Option<i32>,
}

/// What the user has open.
#[derive(Clone, Debug, Default)]
pub struct Here {
   pub channel: Option<String>,
   pub guild:   Option<String>,
   pub me:      Option<String>,
}

/// Something the user should hear about outside the settings page.
pub enum Notice<'a> {
   /// The site has a newer loader or newer plugins.
   UpdateAvailable(&'a Update),
   /// Plugins updated in place.
   PluginsUpdated(&'a [String]),
}

/// A plugin's banner.
#[derive(Clone, Copy, Debug)]
pub struct Banner<'a> {
   pub title:   &'a str,
   pub body:    Option<&'a str>,
   /// Stays until it is closed, else a few seconds.
   pub sticky:  bool,
   /// Drawn on its left where the platform draws one.
   pub picture: Option<BannerPicture<'a>>,
   /// What a press on the banner opens.
   pub link:    Option<BannerLink<'a>>,
}

/// A link on a plugin's banner.
#[derive(Clone, Copy, Debug)]
pub struct BannerLink<'a> {
   /// A URL the plugin may open.
   pub url:     &'a str,
   /// The running copy of the plugin that showed the banner, for
   /// [`Platform::forget_banner_links`].
   pub session: u64,
}

/// A picture on a plugin's banner, like an avatar or a server icon.
#[derive(Clone, Copy, Debug)]
pub struct BannerPicture<'a> {
   /// An `https` URL the plugin may load images from.
   pub url:   &'a str,
   /// A circle, else a square with rounded corners.
   pub round: bool,
}

/// Why the platform could not register a wasm slash command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandRefusal {
   NotOnThisPlatform,
   Taken,
}

/// A wasm plugin's registered slash command.
#[derive(Clone, Debug)]
pub struct WasmCommand {
   pub id:          u64,
   pub name:        String,
   pub description: String,
   pub icon:        Option<IconSpec>,
   pub plugin:      String,
   /// What `declare` declared, or `None` for a `register`ed command, which
   /// takes the text typed after its name.
   pub parameters:  Option<Vec<crate::arguments::Parameter>>,
   /// The subcommands it declared, run by the path after its name, none for
   /// a command without.
   pub subcommands: Vec<crate::arguments::Subcommand>,
}

/// What a wasm slash command left to do once its reply was shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandOutcome {
   Nothing,
   Send(String),
}

pub trait Platform: Sync {
   /// Sends `request` through the platform's own HTTP stack.
   fn send(&self, request: &Request) -> Result<Response, FetchError>;

   /// Runs `sql` with `args` bound to its `?`s over the cache at `database`.
   fn query(&self, database: &Path, sql: &str, args: &[String]) -> Result<Rows, StoreError>;

   /// Sends `method path` with Phoenix's session headers and waits for the
   /// answer.
   fn discord(
      &self,
      method: &str,
      path: &str,
      headers: Vec<(String, String)>,
      body: Vec<u8>,
   ) -> Result<Response, DiscordError>;

   /// Opens Phoenix's `OAuth2` authorize flow and returns the redirect URL.
   fn authorize(&self, request: &Authorization) -> Result<String, DiscordError>;

   /// Marks each server in `guilds` read the way the client's own Mark As
   /// Read does.
   fn mark_read(&self, _guilds: &[u64]) -> Result<(), DiscordError> {
      Err(DiscordError::NotOnThisPlatform)
   }

   /// Has Discord send its presence again, as `application` when it is one.
   /// Blocks for a moment. Desktop only.
   fn publish_presence(&self, _application: &str) -> Result<(), DiscordError> {
      Err(DiscordError::NotOnThisPlatform)
   }

   /// Changes whether the account shares the games it plays, through Discord's
   /// own user settings update. Desktop only.
   fn set_game_activity(&self, _shown: bool) -> Result<(), DiscordError> {
      Err(DiscordError::NotOnThisPlatform)
   }

   /// Turns the account's switch `key`, a dotted settings key like
   /// `status.show_current_game`, on or off through Discord's own user
   /// settings update. Desktop only.
   fn set_account_switch(&self, _key: &str, _on: bool) -> Result<(), DiscordError> {
      Err(DiscordError::NotOnThisPlatform)
   }

   /// Sets the account's text setting `key` the same way. Desktop only.
   fn set_account_text(&self, _key: &str, _text: &str) -> Result<(), DiscordError> {
      Err(DiscordError::NotOnThisPlatform)
   }

   /// Sets the account's status through Discord's own user settings update.
   /// Desktop only.
   fn set_account_status(&self, status: AccountStatus) -> Result<(), DiscordError> {
      self.set_account_text("status.status", status.name())
   }

   /// Mutes, deafens or leaves voice the way Discord's own buttons do.
   /// Desktop only.
   fn voice(&self, _action: VoiceAction) -> Result<(), DiscordError> {
      Err(DiscordError::NotOnThisPlatform)
   }

   /// Starts Go Live on `source`, or switches the running stream to it, the
   /// way the Go Live window's source tiles do. `sound` overrides Discord's
   /// saved Go Live sound for this start.
   fn share_screen(&self, _source: &str, _sound: Option<bool>) -> Result<(), DiscordError> {
      Err(DiscordError::NotOnThisPlatform)
   }

   /// Stops stream `key` the way its tile's stop does.
   fn stop_stream(&self, _key: &str) -> Result<(), DiscordError> {
      Err(DiscordError::NotOnThisPlatform)
   }

   /// What the account's last Go Live start shared, from any path, which is
   /// the running stream's while one runs.
   fn last_share(&self) -> Option<Share> {
      None
   }

   /// The sources Go Live can share.
   fn share_sources(&self) -> Result<ShareSources, DiscordError> {
      Err(DiscordError::NotOnThisPlatform)
   }

   /// The Go Live source id of the display under the cursor.
   fn cursor_screen(&self) -> Option<String> {
      None
   }

   /// The account in front, on a platform that keeps several signed in at
   /// once. Plugin hooks ask from Discord's own threads, so it reads only
   /// what the platform already holds and never calls into Discord.
   fn front_account(&self) -> FrontAccount {
      FrontAccount::Untracked
   }

   /// The desktop account switcher settled on another account.
   fn account_switched(&self) {}

   /// Whether a client signed in as `user` runs now, which tells the account
   /// Discord's switcher names from one it no longer runs. False where the
   /// platform can't tell.
   fn runs_account(&self, _user: u64) -> bool {
      false
   }

   /// Whether all gateway and history traffic belongs to this one user.
   /// A platform serving multiple accounts must verify that it has just one.
   fn only_account(&self, _user: u64) -> bool {
      cfg!(any(target_os = "android", target_os = "ios"))
   }

   /// The store, by address, that gateway handlers get for the client signed
   /// in as `user`. None before its first event and wherever the platform
   /// can't be sure, since a guess would reach another account.
   fn account_store(&self, _user: u64) -> Option<usize> {
      None
   }

   /// Whether the message box on screen is `user`'s. Desktop can show another
   /// account in a window of its own without bringing it to the front.
   fn composes_as(&self, user: u64) -> bool {
      self.only_account(user)
   }

   /// Every account a client runs signed in as, the one in front first.
   /// Where the platform keeps one account, that one.
   fn signed_in(&self) -> Vec<u64> {
      crate::account::current_user().into_iter().collect()
   }

   /// [`Platform::discord`] as `user`, in front or not, on a platform that
   /// keeps several accounts signed in. Elsewhere only the account in front.
   fn discord_as(
      &self,
      user: u64,
      method: &str,
      path: &str,
      headers: Vec<(String, String)>,
      body: Vec<u8>,
   ) -> Result<Response, DiscordError> {
      if crate::account::current_user() == Some(user) {
         self.discord(method, path, headers, body)
      } else {
         Err(DiscordError::NoSession)
      }
   }

   /// The OS and CPU plugins are matched against, as `std::env::consts`
   /// names them.
   fn host(&self) -> (&'static str, &'static str) {
      (std::env::consts::OS, std::env::consts::ARCH)
   }

   /// Keeps the platform's own JS state in `ctx`'s userdata.
   fn init(&self, ctx: &Ctx<'_>) -> rquickjs::Result<()>;

   /// Adds the platform's namespaces to a plugin's `phoenix` object, the
   /// ones `permissions` grants.
   fn api<'js>(
      &self,
      ctx: &Ctx<'js>,
      plugin: &str,
      permissions: &Permissions,
      api: &Object<'js>,
      messages: &Object<'js>,
   ) -> rquickjs::Result<()>;

   /// Adds what only the console prompt's `phoenix` object gets.
   fn console<'js>(&self, _ctx: &Ctx<'js>, _phoenix: &Object<'js>) -> rquickjs::Result<()> {
      Ok(())
   }

   /// Drops what `plugin` registered with the platform.
   fn unload(&self, ctx: &Ctx<'_>, plugin: &str);

   /// Starts the staff unlock against `image`.
   fn staff(&self, image: &'static Image<'static>);

   /// Runs first in every gateway handler call, with the store it received.
   fn gateway(&self, store: *mut c_void);

   /// Hands a queued gateway event to every open gateway until `expires`, where
   /// the platform can, instead of waiting for the next dispatch.
   fn deliver(&self, _event: &str, _data: &str, _expires: Instant) {}

   /// A plugin hook changed the text of a message from `original` to `shown`.
   fn rewritten(&self, _original: String, _shown: String) {}

   /// Runs before the plugins load, with phoenix's home directory.
   fn before_plugins(&self, _home: &Path) {}

   /// Runs once the plugins loaded. `first_run` is true when the user had no
   /// saved choices yet.
   fn started(&self, first_run: bool, plugins: &[String]);

   /// A plugin was turned on or off, installed, or removed after the start.
   fn plugins_changed(&self) {}

   /// Redraws the settings pages, after what they show changed.
   fn refresh(&self);

   /// A line was logged by the module `target`.
   fn logged(&self, _target: &str) {}

   fn toast(&self, message: &str);

   fn notify(&self, notice: Notice<'_>);

   /// Shows plugin `plugin`'s banner.
   fn banner(&self, _plugin: &str, _banner: Banner<'_>) {}

   /// Takes the [`BannerLink`]s of `session`, a running copy of a wasm plugin
   /// that has stopped, off its banners. The banners stay to be read.
   fn forget_banner_links(&self, _session: u64) {}

   /// The Discord build this runs in, as `web/discord.json` and the site's
   /// `discord_loaders` name it, when the platform reads one.
   fn discord_build(&self) -> Option<DiscordBuild> {
      None
   }

   /// The UTC day the running Discord's source was committed, `YYYY-MM-DD`,
   /// which plugins' `min-discord` is compared to, when the platform reads one.
   fn discord_date(&self) -> Option<String> {
      None
   }

   /// What replaces the running loader with the site's newer one.
   fn loader_updates(&self) -> LoaderUpdates {
      LoaderUpdates::ByHand
   }

   /// How the user gets a newer loader when [`Self::loader_updates`] is
   /// [`LoaderUpdates::ByHand`].
   fn loader_update_hint(&self) -> &'static str {
      "restart Discord to update"
   }

   /// Installs the site's loader `version`, with `update`'s plugins, and
   /// releases `slot` when done.
   fn update_loader(&self, _slot: Slot, _version: &str, _update: &Update) {}

   /// Answers a debug shell request the core does not know.
   fn route(&self, _request: &remote::Request) -> Option<remote::Reply> {
      None
   }

   /// The endpoints [`Self::route`] answers, for the debug shell's help.
   fn routes(&self) -> &'static str {
      ""
   }

   /// What support asks about this device and Discord first, as labeled
   /// lines for `/debug`.
   fn about(&self) -> Vec<(&'static str, String)> {
      Vec::new()
   }

   /// Adds or replaces the wasm button `id` in `slot`. A press reaches
   /// [`crate::wasm_button_pressed`].
   fn mount_button(
      &self,
      _plugin: &str,
      _slot: MountSlot,
      _id: u64,
      _button: &ButtonSpec,
   ) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Redraws the mounted wasm button `id` in place.
   fn update_button(&self, _id: u64, _button: &ButtonSpec) {}

   fn unmount(&self, _id: u64) {}

   /// Draws the picture at `url`, an `http(s)` URL the plugin may load, in
   /// place of server folder `folder`'s icons as picture `id`, until
   /// [`Self::unmount`] takes `id` down. The latest picture for a folder
   /// shows.
   fn set_folder_icon(&self, _id: u64, _folder: u64, _url: &str) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Shows a button beside selected message text until unmounted.
   fn add_selection_button(&self, _id: u64, _icon: &IconSpec) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Takes `shortcut` from Discord as wasm shortcut `id`. A press reaches
   /// [`crate::wasm_button_pressed`].
   fn add_shortcut(&self, _id: u64, _shortcut: ShortcutSpec) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn remove_shortcut(&self, _id: u64) {}

   /// Whether the voice connection panel can show an extra line.
   fn voice_status(&self) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn show_voice_status(&self, _id: u64, _text: Option<&str>) {}

   /// Whether wasm shortcut `id` is pressed again by each repeat of its key.
   fn repeat_shortcut(&self, _id: u64, _on: bool) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Like [`Self::add_shortcut`] for wasm shortcut `id`, but in any app and
   /// also without Ctrl or Alt, and the focused app still gets the key.
   fn add_global_shortcut(&self, _id: u64, _shortcut: ShortcutSpec) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn remove_global_shortcut(&self, _id: u64) {}

   /// Starts taking the next key pressed with its modifiers in any app, which
   /// no app sees, as a shortcut for plugin `owner` to hold, for `timeout`.
   /// Returns the wait for it, which may run on another thread: `None` for
   /// Escape, the time running out, or [`Self::cancel_shortcut_recording`].
   /// Dropping the wait unrun ends the recording.
   fn record_shortcut(&self, _owner: &str, _timeout: Duration) -> Result<ShortcutWait, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Ends only the recording with the ID returned by `record_shortcut`.
   fn cancel_shortcut_recording(&self, _id: u64) {}

   /// Whether this platform can draw wasm user panels now.
   fn user_panels(&self) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Draws wasm user panel `id` as `panel`, adding it the first time, or
   /// hides it with `None`.
   fn show_user_panel(&self, _id: u64, _panel: Option<&PanelSpec>) {}

   fn remove_user_panel(&self, _id: u64) {}

   /// Sets the custom sections shown above Direct Messages in the desktop Home
   /// DM list, for registration `id`, until [`Self::remove_dm_list`].
   fn set_dm_list(&self, _id: u64, _layout: DmListLayoutSpec) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Replaces the Home DM list layout previously set as `id`.
   fn update_dm_list(&self, _id: u64, _layout: DmListLayoutSpec) {}

   fn remove_dm_list(&self, _id: u64) {}

   /// Draws `page` as a floating panel over Discord's own window. Desktop
   /// only, and `close_page` and `update_page` take it as any page.
   fn open_floating_panel(
      &self,
      _id: u64,
      _page: &PageSpec,
      _look: &FloatingPanelLook,
   ) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Draws `page` as a menu under the header button mounted as `button`.
   /// Desktop only, and `close_page` and `update_page` take it as any page.
   fn open_button_menu(&self, _id: u64, _button: u64, _page: &PageSpec) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Changes an open floating panel in place. Desktop only.
   fn set_floating_panel(&self, _id: u64, _look: &FloatingPanelLook) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Draws `page`'s nodes on `plugin`'s settings page, in place of the
   /// notice with key `place` or below the settings without one. Desktop only,
   /// and `close_page` and `update_page` take it as any page.
   fn mount_settings_nodes(
      &self,
      _id: u64,
      _plugin: &str,
      _place: Option<&str>,
      _page: &PageSpec,
   ) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Draws `page`'s nodes over the account row, as high as their root says.
   /// Desktop only, and `close_page` and `update_page` take it as any page.
   fn mount_user_panel(&self, _id: u64, _page: &PageSpec) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Draws `page`'s nodes in a box of Discord's own. Desktop only, and
   /// `close_page` and `update_page` take it as any page.
   fn mount_in_box(&self, _id: u64, _place: &BoxPlace, _page: &PageSpec) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Opens wasm page `id`. What the user does there reaches
   /// [`crate::wasm_page_event`].
   fn open_page(&self, _id: u64, _page: &PageSpec) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Redraws open page `id` from `page`.
   fn update_page(&self, _id: u64, _page: &PageSpec) {}

   fn close_page(&self, _id: u64) {}

   fn here(&self) -> Here {
      Here::default()
   }

   /// Input identity on hosts that mirror a single composer.
   fn composer_input(&self) -> Option<i32> {
      None
   }

   fn insert_composer(
      &self,
      _target: Option<ComposerTarget>,
      _text: &str,
   ) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// What the requested or open channel's message box holds, or `None` without
   /// one to read and when it may be another account's than the one in
   /// front.
   fn composer_text(&self, _target: Option<ComposerTarget>) -> Option<String> {
      None
   }

   fn composer_visible(&self, _target: ComposerTarget) -> bool {
      false
   }

   /// Starts `gesture` on `message` as a double tap that picked it would.
   fn start_gesture(&self, _message: u64, _gesture: Gesture) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Opens Discord's voice message recorder in `channel`.
   fn record_voice(&self, _channel: u64) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Registers a wasm plugin's slash command with the platform's `/` list.
   fn command_added(&self, _command: &WasmCommand) -> Result<(), CommandRefusal> {
      Err(CommandRefusal::NotOnThisPlatform)
   }

   fn command_removed(&self, _id: u64) {}

   fn copy(&self, _text: &str) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn open_url(&self, _url: &str) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Asks the user for one file ending in one of `extensions`, or any when
   /// empty, and waits for the answer. `None` when they picked nothing.
   fn open_file(&self, _title: &str, _extensions: &[String]) -> Result<Option<PathBuf>, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Keeps an encoded picture in memory and returns the URL it draws from.
   fn show_picture(&self, _bytes: Vec<u8>) -> Result<String, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Draws `emoji` from the system's emoji font, `side` pixels wide and high.
   fn draw_emoji(&self, _emoji: &str, _side: u32) -> Result<EmojiPicture, String> {
      Err("not on this platform".to_owned())
   }

   /// Opens the picture at `url` in the client's media viewer.
   fn open_image(&self, _url: &str) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// The client's own text for each intl key of `asked` in the language it
   /// shows, or the English beside it.
   fn discord_texts(&self, asked: &[(String, String)]) -> Vec<String> {
      asked.iter().map(|(_, english)| english.clone()).collect()
   }

   /// Holds `tweak` for plugin `plugin`.
   fn take(&self, _plugin: &str, _tweak: Tweak) -> Result<Holding, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Hides the views with accessibility id `id` for plugin `plugin`.
   fn hide(&self, _plugin: &str, _id: &str) -> Result<Holding, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn let_go(&self, _holding: Holding) {}

   /// Discord's bundled sounds, like `message1`.
   fn sounds(&self) -> Result<Vec<String>, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Plays `source` at `volume` percent in place of sound `name` for plugin
   /// `plugin`, until [`Self::let_go`].
   fn replace_sound(
      &self,
      _plugin: &str,
      _name: &str,
      _source: SoundSource,
      _volume: u8,
   ) -> Result<Holding, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// The sound files kept for plugin `plugin`, oldest first.
   fn sound_files(&self, _plugin: &str) -> Result<Vec<SoundFile>, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Asks plugin `plugin`'s user for a sound file and keeps a copy. Blocks.
   fn add_sound_file(&self, _plugin: &str) -> Result<Option<SoundFile>, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Keeps `bytes` as a sound file of `plugin` known as `name`. Blocks.
   fn keep_sound_file(
      &self,
      _plugin: &str,
      _name: &str,
      _bytes: &[u8],
   ) -> Result<SoundFile, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Keeps a copy of the file imported for sound `name` among `plugin`'s.
   fn adopt_sound_file(&self, _plugin: &str, _name: &str) -> Result<Option<SoundFile>, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Deletes the file `id` that [`Self::sound_files`] listed for `plugin`.
   fn delete_sound_file(&self, _plugin: &str, _id: &str) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Plays `source` once at `volume` percent. Blocks until it ended.
   fn preview_sound(
      &self,
      _plugin: &str,
      _source: SoundSource,
      _volume: u8,
   ) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn stop_sound_preview(&self) {}

   /// Asks plugin `plugin`'s user for a sound file and keeps it for sound
   /// `name`. Blocks.
   fn import_sound(&self, _plugin: &str, _name: &str) -> Result<bool, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Turns double taps on messages on or off. On, each reaches [`crate::wasm_double_tap`].
   fn double_taps(&self, _on: bool) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Turns voice channel join interception on or off. On, each user-initiated
   /// join reaches [`crate::wasm_voice_join`].
   fn voice_joins(&self, _on: bool) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Magnifies the media viewer's picture under the pointer while it is
   /// pressed, or stops. The zoom and size a press ends with reach
   /// [`crate::wasm_lens_changed`] with the id that came with its lens.
   fn image_lens(&self, _lens: Option<(u64, ImageLens)>) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Turns single clicks on messages on or off. On, each reaches
   /// [`crate::wasm_message_click`].
   fn message_clicks(&self, _on: bool) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Turns clicks on the "(edited)" mark of messages on or off. On, it
   /// points, and each click reaches [`crate::wasm_edited_click`].
   fn edited_clicks(&self, _on: bool) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }


   /// The keys held down in Discord's window right now, `None` where the OS
   /// can't tell.
   fn keys_held(&self) -> Option<HeldKeys> {
      None
   }

   /// Whether one of Discord's windows is in front with the keyboard focus,
   /// `None` where the OS can't tell.
   fn window_focused(&self) -> Option<bool> {
      None
   }

   /// Whether wasm plugins take `picker`'s presses, through
   /// [`crate::wasm_emoji_pick`] and [`crate::wasm_sticker_pick`].
   fn pickers(&self, _picker: Picker, _on: bool) {}

   fn themes(&self) -> Result<Vec<ThemeInfo>, LookError> {
      Err(LookError::NotOnThisPlatform)
   }

   /// Shows `look` until [`Self::drop_look`] with the same `id`, or a newer look of its kind.
   fn set_look(&self, _id: u64, _look: &Look) -> Result<(), LookError> {
      Err(LookError::NotOnThisPlatform)
   }

   fn drop_look(&self, _id: u64) {}

   fn open_themes_folder(&self) -> Result<(), LookError> {
      Err(LookError::NotOnThisPlatform)
   }

   /// Show an existing export directory in the file manager. Blocks.
   fn show_folder(&self, _dir: &Path) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// The secret plugin `plugin` keeps as `name` in the system's store. Blocks,
   /// also while the system asks the user to unlock the store.
   fn secret(&self, _plugin: &str, _name: &str) -> Result<Option<String>, SecretError> {
      Err(SecretError::NotOnThisPlatform)
   }

   /// Keeps `value` there, or removes what was kept when `None`. Blocks.
   fn set_secret(
      &self,
      _plugin: &str,
      _name: &str,
      _value: Option<&str>,
   ) -> Result<(), SecretError> {
      Err(SecretError::NotOnThisPlatform)
   }

   /// Native Save As dialog. Blocks until the user chooses a path or cancels.
   fn save_path(&self, _suggested: &str) -> Result<Option<PathBuf>, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// One document the user agrees to give a phone plugin. Blocks.
   fn pick_file(
      &self,
      _plugin: &str,
      _active: &dyn Fn() -> bool,
   ) -> Result<Option<crate::arguments::Attachment>, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Asks before publishing a new file to Downloads. Blocks until the user answers.
   fn save_download(
      &self,
      _plugin: &str,
      _name: &str,
      _bytes: &[u8],
      _active: &dyn Fn() -> bool,
   ) -> Result<Option<String>, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn font_families(&self) -> Result<Vec<String>, LookError> {
      Err(LookError::NotOnThisPlatform)
   }

   /// Hands the client the font file `bytes` for this run and answers the
   /// families in it. May take a moment.
   fn load_font(&self, _bytes: Vec<u8>) -> Result<Vec<String>, LookError> {
      Err(LookError::NotOnThisPlatform)
   }

   /// Asks for a font file and keeps it as plugin `plugin`'s. Blocks.
   fn import_font(&self, _plugin: &str) -> Result<bool, LookError> {
      Err(LookError::NotOnThisPlatform)
   }

   /// Blocks.
   fn set_face(&self, _plugin: &str, _face: Face) -> Result<(), LookError> {
      Err(LookError::NotOnThisPlatform)
   }

   fn restart(&self) -> Result<(), LookError> {
      Err(LookError::NotOnThisPlatform)
   }

   /// What a native library's `query` asks the platform, like a locator's
   /// result as JSON. `None` for what the platform doesn't know.
   fn native_query(&self, _what: &str) -> Option<String> {
      None
   }

   /// Message `id` as JSON, as the client last drew it, for messages its
   /// cache never stored. `None` sends `stores.find-message` to the cache.
   fn drawn_message(&self, _id: u64) -> Option<Arc<str>> {
      None
   }

   /// Message `id` as JSON, as the client fetched it, for messages its cache
   /// does not store. Asked once the cache has none.
   fn fetched_message(&self, _id: u64) -> Option<Arc<str>> {
      None
   }

   /// Asks every visible window for a frame, for a native library drawing
   /// something that moves.
   fn request_frames(&self) {}

   /// Keeps visible windows presenting on every display refresh (turning off
   /// GPUI's damage tracking, hooking `Window::present`, and running a frame
   /// pump) while `on`, or puts things back when `!on`. Returns whether this
   /// build supports it.
   fn animate_frames(&self, _on: bool) -> bool {
      false
   }

   /// From inside a window's draw: asks for that window to present again once
   /// `Window::present` finishes, without re-laying out its UI. When
   /// `pace_with_display`, Wayland chains the next frame on the compositor's
   /// frame callback instead of waiting for a timer.
   fn present_again(&self, _pace_with_display: bool) {}

   /// What `native::backdrop` answers or a plugin's native consent may have
   /// changed, so a theme counting on a background shader can show opaque
   /// while none draws. Runs off Discord's UI and render threads.
   fn backdrop_changed(&self) {}

   /// Shows a picker of `options`, or with `message` a dialog, and waits for
   /// the index picked, `None` when dismissed. Blocks, so call it off
   /// Discord's UI threads.
   fn choose(
      &self,
      title: Option<&str>,
      message: Option<&str>,
      options: &[ChoiceSpec],
   ) -> Result<Option<u32>, UiRefusal> {
      (self.open_choice(title, message, options)?.wait)()
   }

   /// Publish the dialog before returning, without waiting for an answer.
   fn open_choice(
      &self,
      _title: Option<&str>,
      _message: Option<&str>,
      _options: &[ChoiceSpec],
   ) -> Result<OpenChoice, UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Whether pages can hold `control`, drawn by the client's own component.
   fn page_control(&self, _control: PageControl) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn action_added(&self, _action: &WasmAction) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn action_removed(&self, _action: &WasmAction) {}

   /// Moves action `id`'s row next to Discord's own row named `row`, like
   /// `mark-read`, in the menus that have it.
   fn place_action(&self, _id: u64, _side: MenuSide, _row: &str) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Adds `action` to the GIF picker's menu. Pressing it reaches
   /// [`crate::wasm_gif_press`].
   fn gif_action_added(&self, _action: &WasmGifAction) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn gif_action_removed(&self, _action: &WasmGifAction) {}

   /// Adds `button` to the message hover bar.
   fn hover_button_added(&self, _button: &WasmHoverButton) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn hover_button_removed(&self, _id: u64) {}

   /// Whether files dropped on or pasted into a chat pass through
   /// [`crate::offer_dropped_files`].
   fn takes_dropped_files(&self) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Adds the files at `paths` to `channel`'s upload prompt when its chat
   /// next draws, as dropped or, when `pasted`, pasted ones. Never blocks.
   fn stage_files(&self, _channel: u64, _pasted: bool, _paths: Vec<PathBuf>) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Runs a wave 2 surface operation and returns its JSON answer.
   fn surface_call(&self, _call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
      Err(SurfaceError::NotOnThisPlatform)
   }

   /// Starts sending `listener`'s events. Refusing it drops the registration.
   fn surface_listened(&self, _listener: &SurfaceListener) -> Result<(), SurfaceError> {
      Err(SurfaceError::NotOnThisPlatform)
   }

   /// Stops what plugin `owner` still plays or records through the audio
   /// surface, once it is turned off.
   fn silence(&self, _owner: &str) {}

   /// Stops what [`Platform::surface_listened`] started.
   fn surface_unlistened(&self, _listener: &SurfaceListener) {}

   /// Opens the client's media viewer on `items` at `index`, which is in
   /// range and `items` nonempty.
   fn open_media(&self, _items: &[MediaItem], _index: usize) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Adds `action` as a button on the media in messages. Pressing it reaches
   /// [`crate::wasm_media_press`].
   fn media_action_added(&self, _action: &WasmMediaAction) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn media_action_removed(&self, _action: &WasmMediaAction) {}

   /// Adds `completions` to the message box's `:` autocomplete.
   fn completions_added(&self, _completions: WasmCompletions) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn completions_removed(&self, _id: u64) {}

   /// Takes `fold`, with no messages in it until [`Self::fold_updated`].
   fn fold_added(&self, _fold: MessageFold) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn fold_updated(&self, _id: u64, _messages: Vec<u64>) {}

   fn fold_removed(&self, _id: u64) {}

   /// Whether this client has a place to draw `decoration`.
   fn supports_decoration(&self, _decoration: Decoration) -> Result<(), UiRefusal> {
      Ok(())
   }

   fn decorator_added(&self, _decorator: &WasmDecorator) {}

   fn decorator_removed(&self, _decorator: &WasmDecorator) {}

   /// Whether what decorators draw at `decoration` can be pressed here.
   fn pressable_decorations(&self, _decoration: Decoration) -> bool {
      false
   }

   /// Adds `tab` to profiles. Opening it reaches [`crate::wasm_tab_opened`].
   fn tab_added(&self, _tab: &WasmTab) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   fn tab_removed(&self, _tab: &WasmTab) {}

   /// Draws `page` as `tab`'s page on `user`'s profile, redrawn through
   /// [`Self::update_page`] and taken down through [`Self::close_page`].
   fn show_tab(
      &self,
      _tab: &WasmTab,
      _user: u64,
      _id: u64,
      _page: &PageSpec,
   ) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   /// Forgets what `decorator` drew for item `id`, or for every item, and
   /// asks it again.
   fn redecorate(&self, _decorator: &WasmDecorator, _id: Option<u64>) {}
}

#[cfg(test)]
mod tests {
   use super::{
      Detail,
      Motion,
      MotionKind,
      ShortcutSpec,
   };

   #[test]
   fn a_messages_versions_draw_without_a_piece() {
      let draws = |json| serde_json::from_str::<Detail>(json).unwrap().draws();
      assert!(draws(r#"{"current":[{"text":"now"}]}"#));
      assert!(draws(r#"{"versions":[[{"text":"before"}]]}"#));
      assert!(!draws("{}"));
   }

   fn pulse() -> Motion {
      Motion {
         kind:     MotionKind::Scale,
         frames:   vec![(0.0, 1.0), (0.3, 1.25), (0.6, 1.0), (1.0, 1.0)],
         ms:       1200,
         delay_ms: 150,
         around:   (0.5, 0.5),
      }
   }

   #[test]
   fn a_motion_eases_between_its_frames() {
      let pulse = pulse();
      assert!(pulse.is_valid());
      let is = |ms, value: f32| (pulse.at(ms) - value).abs() < 0.005;
      assert!(is(150, 1.0), "the loop starts after its delay");
      assert!(is(150 + 360, 1.25));
      assert!(is(150 + 180, 1.125), "halfway in time is halfway there");
      assert!(pulse.at(150 + 60) < 1.0 + 0.25 / 6.0, "it starts slowly");
      assert!(is(150 + 1000, 1.0));
      assert!(is(150 + 1200 + 360, 1.25), "it starts over");
   }

   #[test]
   fn a_motion_without_a_whole_loop_is_refused() {
      let with = |frames: Vec<(f32, f32)>| Motion { frames, ..pulse() }.is_valid();
      assert!(!with(vec![(0.0, 1.0)]));
      assert!(!with(vec![(0.0, 1.0), (0.9, 1.0)]));
      assert!(!with(vec![(0.0, 1.0), (0.7, 1.0), (0.3, 1.0), (1.0, 1.0)]));
      assert!(!with(vec![(0.0, 1.0), (1.0, f32::NAN)]));
      assert!(!with(vec![(0.0, -1.0), (1.0, 1.0)]));
   }

   #[test]
   fn a_shortcut_reads_back_what_its_label_says() {
      let spec = ShortcutSpec {
         key:   "t".into(),
         ctrl:  true,
         shift: true,
         alt:   false,
      };
      let label = spec.label();
      assert!(label.ends_with("+Shift+T"), "{label}");
      assert_eq!(ShortcutSpec::parse(&label), Some(spec));
      assert_eq!(
         ShortcutSpec::parse("alt + PageDown").map(|spec| spec.key),
         Some("pagedown".into())
      );
      for refused in ["", "T", "Shift+T", "Ctrl+", "Ctrl+A+B", "Ctrl++"] {
         assert_eq!(ShortcutSpec::parse(refused), None, "{refused}");
      }
   }
}
