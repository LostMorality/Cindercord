//! The one dependency a Sunbird wasm plugin needs. `sunbird_sdk::plugin` and
//! the derives expand to paths through this crate, so a plugin's
//! `wit-bindgen` and allocator always match the SDK's.
//!
//! The interface passes gateway events, tweaks, API endpoints, mount slots,
//! decoration places and account switches by name, so a new one never changes
//! it and plugins built before it keep loading. [`Event`], [`Tweak`], [`Api`],
//! [`Slot`], [`Decoration`] and [`AccountSwitch`] type the names this SDK
//! knows, and [`SendOp`] the opcodes.

pub mod date_time;

pub use sunbird_sdk_macros::{
   Choice,
   FromJson,
   Settings,
   Tag,
   ToJson,
   plugin,
};
#[doc(hidden)]
pub use talc;
#[doc(hidden)]
pub use wit_bindgen;

macro_rules! names {
   ($(#[$meta:meta])* $name:ident { $($(#[$doc:meta])* $variant:ident = $text:literal,)* }) => {
      $(#[$meta])*
      #[derive(Clone, Copy, Debug, PartialEq, Eq)]
      #[non_exhaustive]
      pub enum $name {
         $($(#[$doc])* $variant,)*
      }

      impl $name {
         /// The name the host takes.
         #[must_use]
         pub const fn name(self) -> &'static str {
            match self {
               $(Self::$variant => $text,)*
            }
         }
      }

      impl std::str::FromStr for $name {
         type Err = ();

         fn from_str(name: &str) -> Result<Self, ()> {
            match name {
               $($text => Ok(Self::$variant),)*
               _ => Err(()),
            }
         }
      }
   };
}

names! {
   /// Gateway events by dispatch name, for `gateway.subscribe`, `rewrite.intercept` and
   /// `rewrite.enqueue`. Any other name in the running build's registry works too.
   Event {
      Ready = "READY",
      ReadySupplemental = "READY_SUPPLEMENTAL",
      UserUpdate = "USER_UPDATE",
      UserSettingsProtoUpdate = "USER_SETTINGS_PROTO_UPDATE",
      PresenceUpdate = "PRESENCE_UPDATE",
      MessageCreate = "MESSAGE_CREATE",
      MessageUpdate = "MESSAGE_UPDATE",
      MessageAck = "MESSAGE_ACK",
      MessageDelete = "MESSAGE_DELETE",
      MessageDeleteBulk = "MESSAGE_DELETE_BULK",
      MessageReactionAdd = "MESSAGE_REACTION_ADD",
      MessageReactionRemove = "MESSAGE_REACTION_REMOVE",
      MessageReactionRemoveAll = "MESSAGE_REACTION_REMOVE_ALL",
      MessageReactionRemoveEmoji = "MESSAGE_REACTION_REMOVE_EMOJI",
      GuildCreate = "GUILD_CREATE",
      GuildDelete = "GUILD_DELETE",
      GuildMemberUpdate = "GUILD_MEMBER_UPDATE",
      GuildEmojisUpdate = "GUILD_EMOJIS_UPDATE",
      GuildStickersUpdate = "GUILD_STICKERS_UPDATE",
      ChannelCreate = "CHANNEL_CREATE",
      ChannelUpdate = "CHANNEL_UPDATE",
      ChannelDelete = "CHANNEL_DELETE",
      RelationshipAdd = "RELATIONSHIP_ADD",
      RelationshipUpdate = "RELATIONSHIP_UPDATE",
      RelationshipRemove = "RELATIONSHIP_REMOVE",
      TypingStart = "TYPING_START",
      VoiceStateUpdate = "VOICE_STATE_UPDATE",
      VoiceStateUpdateBatch = "VOICE_STATE_UPDATE_BATCH",
      VoiceServerUpdate = "VOICE_SERVER_UPDATE",
      StreamCreate = "STREAM_CREATE",
      StreamDelete = "STREAM_DELETE",
      PassiveUpdateV2 = "PASSIVE_UPDATE_V2",
      CallCreate = "CALL_CREATE",
      CallDelete = "CALL_DELETE",
   }
}

/// Opcodes of frames the client sends, for `gateway_send::intercept`. Any other
/// opcode works too, except Identify (2) and Resume (6), which carry the
/// session's credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SendOp {
   Heartbeat,
   PresenceUpdate,
   VoiceStateUpdate,
   RequestGuildMembers,
}

impl SendOp {
   /// The opcode the host takes.
   #[must_use]
   pub const fn op(self) -> u32 {
      match self {
         Self::Heartbeat => 1,
         Self::PresenceUpdate => 3,
         Self::VoiceStateUpdate => 4,
         Self::RequestGuildMembers => 8,
      }
   }
}

impl TryFrom<u32> for SendOp {
   type Error = u32;

   fn try_from(op: u32) -> Result<Self, u32> {
      match op {
         1 => Ok(Self::Heartbeat),
         3 => Ok(Self::PresenceUpdate),
         4 => Ok(Self::VoiceStateUpdate),
         8 => Ok(Self::RequestGuildMembers),
         other => Err(other),
      }
   }
}

names! {
   /// Switches that stay on while any plugin holds them, for `tweaks.take` and switch settings.
   /// Desktop has most of them, phones have `NoHaptics`.
   Tweak {
      HideFriendRequestCount = "hide-friend-request-count",
      HideMessageRequestCount = "hide-message-request-count",
      /// The solo DM call disconnect after 3 minutes.
      KeepDmCalls = "keep-dm-calls",
      /// The guild AFK move and disconnect.
      NoAfkMove = "no-afk-move",
      /// Avatars opened in the media viewer can be copied and saved.
      SaveAvatars = "save-avatars",
      /// Images, image links and videos offer Discord's native GIF favorite
      /// star: inline on Windows and x86-64 Linux, in the media viewer on
      /// Android.
      FavoriteMedia = "favorite-media",
      CollapseChannels = "collapse-channels",
      /// Open server folders show in a column beside the server rail, each under its own
      /// tile, and the rail keeps only the tiles. Desktop only.
      FolderColumn = "folder-column",
      /// The server rail runs across the top of the window, with the channels and the chat
      /// below it. [`horizontal_servers`] names the other looks. Desktop only.
      HorizontalServers = "horizontal-servers",
      /// Profile popouts draw every role in their list, not just the ones that fit.
      ExpandProfileRoles = "expand-profile-roles",
      /// A profile's role list starts opened and keeps Discord's toggle, which closes it. Desktop.
      OpenProfileRoles = "open-profile-roles",
      /// The full profile opens wherever Discord would show the profile popout, for the same
      /// person and server. Desktop.
      AlwaysExpandProfiles = "always-expand-profiles",
      /// Forwarding to one destination keeps the current channel open.
      StayAfterForward = "stay-after-forward",
      /// Discord's own Delete on a message deletes it without asking, as it does on Desktop
      /// with Shift held. Requires the `discord_write` grant.
      NoDeleteConfirm = "no-delete-confirm",
      /// A new reply starts with its ping off, and the switch over the message box turns it on
      /// for that reply. On Desktop, Shift on Discord's own Reply starts it with the ping on.
      /// Requires the `discord_write` grant.
      RepliesWithoutPing = "replies-without-ping",
      /// Stops F1 from opening Discord's help page.
      NoF1 = "no-f1",
      /// A clicked mention of someone Discord has not loaded fetches their
      /// profile in place of "You don't have access to this link". Desktop
      /// opens the profile popout, which fetches it. Mobile fetches it and
      /// hands it to response hooks, so the mention can redraw.
      OpenUnloadedUsers = "open-unloaded-users",
      /// Every reaction you add is a super reaction. Desktop only.
      SuperReactions = "super-reactions",
      NoHaptics = "no-haptics",
      SpotifyKeepPlayingInVoice = "spotify-keep-playing-in-voice",
      SpotifyKeepActivityWhenIdle = "spotify-keep-activity-when-idle",
      /// Discord offers Listen Along on a free Spotify account, from its next
      /// start. Desktop only.
      SpotifyFreeListenAlong = "spotify-free-listen-along",
      /// Go Live offers its Nitro and boost tiers (1080p, 1440p, Source, 60 FPS).
      UnlockStreamQuality = "unlock-stream-quality",
      /// Remove ads from newly opened `YouTube` embeds on Android and x86-64 Windows and Linux.
      YoutubeEmbedAds = "youtube-embed-ads",
      /// Retry refused embeds on `youtube-nocookie.com` on x86-64 Windows and Linux.
      YoutubeEmbedUnblock = "youtube-embed-unblock",
      /// Wheel scrolling in the message and DM lists goes as far per line as in Settings,
      /// following Discord's zoom. Linux only.
      WheelLineHeight = "wheel-line-height",
      /// A middle click scrolls the box under it toward the pointer, faster the further the
      /// pointer goes, until the next click, or until the button is let go after a drag.
      /// x86-64 and macOS.
      MiddleClickAutoscroll = "middle-click-autoscroll",
      /// The compositor draws the window's titlebar and frame, and Discord drops its own window
      /// buttons. Applies to windows opened after it is taken, so from the next start. Linux only.
      NativeTitlebar = "native-titlebar",
      /// New and deleted messages appear and disappear without fading.
      /// x86-64 only.
      NoAnimationMessageFade = "no-animation-message-fade",
      /// Typing dots stay still everywhere, as Discord draws them while its window isn't focused.
      /// Desktop.
      NoAnimationTypingDots = "no-animation-typing-dots",
      /// User mentions in messages take the member's role color, text and pill, as
      /// Discord's own mentions of a role do. x86-64 and macOS.
      RoleColorMentions = "role-color-mentions",
      /// Role headers in the member list take their role's color. x86-64 and macOS.
      RoleColorMemberList = "role-color-member-list",
      /// People in a server's voice channels take their role color in the channel list. x86-64
      /// and macOS.
      RoleColorVoiceUsers = "role-color-voice-users",
      /// People in the dialog of who reacted take their role color. x86-64 and macOS.
      RoleColorReactors = "role-color-reactors",
      /// People in the dialog of who voted in a poll take their role color. x86-64 and macOS.
      RoleColorPollVoters = "role-color-poll-voters",
      /// In a message box Enter starts a new line and Ctrl+Enter (Command+Enter on macOS)
      /// sends. x86-64 and macOS.
      CtrlEnterSend = "ctrl-enter-send",
      /// A GIF chosen in the picker goes into the message box as its link instead of being
      /// sent. Desktop.
      GifPaste = "gif-paste",
      /// Discord's own microphone test plays your voice back to you, deafening you to a call
      /// while it runs. Nothing is held before Discord has drawn a chat bar. x86-64 desktop and
      /// macOS.
      MicLoopback = "mic-loopback",
      /// A newly opened GIF picker shows your favorites. Its back button goes to the categories.
      /// Desktop.
      GifPickerFavorites = "gif-picker-favorites",
      /// An Xbox or Epic Games account on a profile opens its page, as accounts Discord has a page
      /// for do. Desktop.
      ConnectionLinks = "connection-links",
      /// The user's own activity card has its buttons, as everyone else's has. x86-64 Desktop.
      OwnActivityButtons = "own-activity-buttons",
      /// The account panel shows the username in place of the status, as with the pointer over it.
      /// x86-64 Desktop.
      AlwaysShowUsername = "always-show-username",
      /// Names in the member list have no font, effect or gradient of their own. A role's plain
      /// color stays. x86-64 Desktop.
      PlainMemberNames = "plain-member-names",
      /// No one's server tag shows next to their name, anywhere. Desktop.
      HideServerTags = "hide-server-tags",
      /// The theme's see-through surfaces show opaque over Discord's own background. Desktop.
      SolidSurfaces = "solid-surfaces",
      /// A server's onboarding leaves its welcome cover at once instead of after 3 seconds.
      /// x86-64 desktop.
      NoOnboardingDelay = "no-onboarding-delay",
      /// Voice channels without the Use Voice Activity permission no longer force push to talk.
      /// Client side only: the server can still keep others from hearing you. x86-64 desktop.
      NoPushToTalk = "no-push-to-talk",
      /// Jumping to a message by a blocked, ignored or likely-spam user goes ahead without the
      /// unblock dialog. x86-64 desktop.
      NoUnblockToJump = "no-unblock-to-jump",
      /// A message that is one link to an inline image or GIF keeps its text. x86-64 desktop.
      KeepImageLinks = "keep-image-links",
      /// Relative times round down, so 1.6 years reads "a year ago". Windows.
      FloorRelativeTime = "floor-relative-time",
      /// The forward picker lists the current channel among its destinations. x86-64 desktop.
      ForwardToSelf = "forward-to-self",
      /// The noise suppression popout's Krisp switch turns noise suppression off in place of
      /// falling back to Standard. x86-64 desktop.
      AltKrisp = "alt-krisp",
      /// Discord's local RPC server never starts, so no `discord-ipc` pipe or socket and no RPC
      /// port opens. Discord starts it early, so the host keeps the hold for the next start.
      /// Declare `restart`. Desktop, from loader 2026.12.24.1700.
      NoRpc = "no-rpc",
      /// Krisp never starts and noise cancellation reads as unsupported, so the voice settings
      /// leave Krisp out. Kept for the next start like `NoRpc`. Desktop, from loader
      /// 2026.12.24.1700.
      BlockKrisp = "block-krisp",
      /// The GIF picker's "Search Klipy" line names Tenor, in the user's language. The newest
      /// hold of the two wins. x86-64 desktop.
      GifSearchTenor = "gif-search-tenor",
      /// The GIF picker's "Search Klipy" line names Giphy, in the user's language. x86-64
      /// desktop.
      GifSearchGiphy = "gif-search-giphy",
      /// The `/` list keeps apps' commands while a reply is open. x86-64 desktop.
      CommandsWhileReplying = "commands-while-replying",
      /// Pinning and unpinning a message skip Discord's confirm dialog. Desktop; not found in this
      /// build until its patch lands.
      BypassPinPrompt = "bypass-pin-prompt",
      /// Opening a blocked user's profile skips the prompt asking whether to view it. Desktop; not
      /// found in this build until its patch lands.
      SkipBlockedProfilePrompt = "skip-blocked-profile-prompt",
      /// A profile you sent a friend request to offers to cancel it in place of a disabled Pending
      /// button. Desktop; not found in this build until its patch lands.
      CancelFriendRequest = "cancel-friend-request",
      /// Forwarding skips the client's NSFW channel check. Desktop; not found in this build until
      /// its patch lands.
      NoForwardNsfwCheck = "no-forward-nsfw-check",
      /// Polls show their vote counts wherever the client asks `can_show_vote_counts`. Desktop; not
      /// found in this build until its patch lands.
      ShowPollVoteCounts = "show-poll-vote-counts",
      /// The server owner's crown shows in large servers too. Desktop; not found in this build
      /// until its patch lands.
      ForceOwnerCrown = "force-owner-crown",
      /// A channel's permission page opens on its advanced view. Desktop; not found in this build
      /// until its patch lands.
      AdvancedPermissions = "advanced-permissions",
      /// A channel's permission page leaves out the simplified permissions card. Desktop; not found
      /// in this build until its patch lands.
      HideSimplifiedPermissions = "hide-simplified-permissions",
      /// That card folds away under a "Simplified permissions" title with a caret, open at first.
      /// Desktop, on x86-64.
      CollapseSimplifiedPermissions = "collapse-simplified-permissions",
      /// The same, folded at first each time the page opens.
      CollapseSimplifiedPermissionsClosed = "collapse-simplified-permissions:closed",
      /// Role and permission edits skip the lockout prevention check ("Pretty sure you don't want
      /// to do this"). Desktop; not found in this build until its patch lands.
      NoPermissionLockout = "no-permission-lockout",
      /// Channel and permission edits skip the check that keeps a server compatible with
      /// onboarding. Desktop; not found in this build until its patch lands.
      NoOnboardingRequirements = "no-onboarding-requirements",
      /// Pending friend requests list newest first. Desktop; not found in this build until its
      /// patch lands.
      SortFriendRequests = "sort-friend-requests",
      /// Each pending friend request shows the date it arrived. Desktop; not found in this build
      /// until its patch lands.
      FriendRequestDates = "friend-request-dates",
      /// Settings' blocked accounts have a search box, and each blocked or ignored account a
      /// button showing its profile. Desktop; not found in this build until its patch lands.
      BlockedUserTools = "blocked-user-tools",
      /// The client takes the linked Spotify account as Premium, so Listen Along works on a free
      /// one. Desktop; not found in this build until its patch lands.
      SpotifyPremium = "spotify-premium",
      /// Copy Message Link copies a discord.com link whichever build (PTB, Canary) runs. Desktop;
      /// not found in this build until its patch lands.
      NormalizeMessageLinks = "normalize-message-links",
      /// Names show tags for owners, administrators, moderators and the like, drawn like Discord's
      /// BOT and APP tags. Desktop; not found in this build until its patch lands.
      MoreUserTags = "more-user-tags",
      /// Joining voice no longer sets the automatic default hang status. One you pick yourself
      /// stays. Desktop; not found in this build until its patch lands.
      NoDefaultHangStatus = "no-default-hang-status",
      /// Muted servers keep their activity badge in the server list. Desktop; not found in this
      /// build until its patch lands.
      MutedServersActivityBadge = "muted-servers-activity-badge",
      /// Dialogs open and close without their 300 ms animation. Desktop; not found in this build
      /// until its patch lands.
      NoModalAnimation = "no-modal-animation",
      /// Your own camera preview is not mirrored. Desktop; not found in this build until its patch
      /// lands.
      NoMirroredCamera = "no-mirrored-camera",
      /// The activity section above the member list is gone. Desktop; not found in this build until
      /// its patch lands.
      RemoveActivitySection = "remove-activity-section",
      /// Profiles show every badge in place of collapsing the rest behind +n. Desktop; not found in
      /// this build until its patch lands.
      ShowAllBadges = "show-all-badges",
      /// The server list's voice indicator hides when every active voice channel is muted. Desktop;
      /// not found in this build until its patch lands.
      HideMutedVoiceIndicator = "hide-muted-voice-indicator",
      /// The server sidebar leaves out the Suggested channels category. Desktop; not found in this
      /// build until its patch lands.
      RemoveChannelSuggestions = "remove-channel-suggestions",
      /// The streams and videos of a call, picture in picture too, keep playing while Discord is
      /// unfocused, hidden or minimized. Discord then never treats itself as hidden, so it uses
      /// more resources. x86-64 Windows.
      NeverPausePreviews = "never-pause-previews",
      /// A collapsed category shows none of its channels and threads, unread and mentioned ones
      /// too. x86-64 Windows.
      HideCollapsedChannels = "hide-collapsed-channels",
      /// The channel list keeps the channels a server moved into its Server Guide's resources.
      /// x86-64 Windows.
      ShowResourceChannels = "show-resource-channels",
      /// The prompt to adopt a server tag no longer shows. Desktop; not found in this build until
      /// its patch lands.
      NoAdoptTagPrompt = "no-adopt-tag-prompt",
      /// File attachments show a Download button at their top right. Desktop; not found in this
      /// build until its patch lands.
      RestoreFileDownloadButton = "restore-file-download-button",
      /// Role icons show next to names in compact mode. Desktop; not found in this build until its
      /// patch lands.
      ForceRoleIcon = "force-role-icon",
      /// The header bar has an Account Standing button. Desktop; not found in this build until its
      /// patch lands.
      AccountStandingButton = "account-standing-button",
      /// No gap between a code block and the text under it. Desktop; not found in this build until
      /// its patch lands.
      FixCodeblockGap = "fix-codeblock-gap",
      /// Pasting a link over selected text pastes the link, not a masked link. Desktop; not found
      /// in this build until its patch lands.
      NoMaskedUrlPaste = "no-masked-url-paste",
      /// Discord no longer opens Quests when it starts. Desktop; not found in this build until its
      /// patch lands.
      NoQuestsOnStartup = "no-quests-on-startup",
      /// The typing bar shows the plain dots, not the typer's custom typing style. Desktop; not
      /// found in this build until its patch lands.
      PlainTypingDots = "plain-typing-dots",
      /// Idle, do not disturb, streaming and offline are drawn as the filled circle of online, each
      /// in its own color. The phone of a status from a phone stays, which only online has. Desktop.
      PlainStatusIcons = "plain-status-icons",
      /// Someone idle or on do not disturb on their phone shows the phone in that status' color, as
      /// online people do. Desktop on x86-64.
      ColorMobileStatus = "color-mobile-status",
      /// Settings opens without its slide-in animation and delay. Desktop; not found in this
      /// build until its patch lands.
      NoSettingsAnimation = "no-settings-animation",
      /// Use the Shift layout for hovered messages. Windows x64 only.
      ExpandedMessageToolbar = "expanded-message-toolbar",
      /// Limit the taskbar badge to the active account. Windows x64 only.
      ActiveAccountBadge = "active-account-badge",
      /// A collapsed server folder shows the folder glyph an open one shows, in the folder's
      /// colour, in place of its servers' icons, and without its mention and voice badges.
      /// Desktop.
      PlainFolderIcons = "plain-folder-icons",
      /// Selecting a server outside every folder, or Home or a DM, closes every server folder.
      /// Desktop.
      FolderCloseOutside = "folder-close-outside",
      /// Pressing Home closes every server folder. Desktop.
      FolderCloseHome = "folder-close-home",
      /// Opening a server folder closes the others. Desktop.
      FolderCloseOthers = "folder-close-others",
      /// Selecting a server in an open folder closes that folder. Desktop.
      FolderCloseSelected = "folder-close-selected",
      /// Selecting a server in a closed folder, as switching channels does, opens that folder.
      /// Desktop.
      FolderForceOpen = "folder-force-open",
      /// The bars of a voice message that plays are as tall as each pitch is loud, low ones on the
      /// left. x86-64 Windows and Linux.
      VoiceMessageSpectrum = "voice-message-spectrum",
      /// The wave of a voice message that plays is a line over its bars. x86-64 Windows and Linux.
      VoiceMessageWave = "voice-message-wave",
   }
}

/// Where the servers of the row of [`horizontal_servers`] sit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowAlign {
   /// Where the row begins: its left end, or its right one when reversed.
   #[default]
   Start,
   Center,
   End,
}

/// The `tweaks.take` name of [`Tweak::HorizontalServers`] at the window's
/// `bottom` or top, its servers placed by `align`, Home first from the left or
/// from the right with `reverse`. The last one taken wins.
#[must_use]
pub fn horizontal_servers(bottom: bool, align: RowAlign, reverse: bool) -> String {
   let mut name = Tweak::HorizontalServers.name().to_owned();
   if bottom {
      name.push_str(":bottom");
   }
   match align {
      RowAlign::Start => {},
      RowAlign::Center => name.push_str(":center"),
      RowAlign::End => name.push_str(":end"),
   }
   if reverse {
      name.push_str(":reverse");
   }
   name
}

/// The `tweaks.take` name that shows `count` quick reactions (1 to 20) in
/// Desktop's message hover bar in place of 3.
#[must_use]
pub fn quick_reactions(count: u8) -> String {
   format!("quick-reactions-{count}")
}

/// The `tweaks.take` name that shows `count` quick reactions (1 to 42) in
/// Desktop's message context menu.
#[must_use]
pub fn menu_quick_reactions(count: u8) -> String {
   format!("menu-quick-reactions-{count}")
}

/// The `tweaks.take` name that lets the image crop tool for avatars, banners
/// and icons zoom in `zoom` times, 2 (Discord's own) to 16. Desktop.
#[must_use]
pub fn avatar_zoom(zoom: u8) -> String {
   format!("avatar-zoom-{zoom}")
}

/// The `tweaks.take` name that lets Discord save `count` accounts to switch
/// between, 0 for any number. A login saved this way stays when the tweak is
/// let go. Desktop.
#[must_use]
pub fn max_accounts(count: u32) -> String {
   format!("max-accounts-{count}")
}

/// The `tweaks.take` name that plays Discord's own sounds (notifications,
/// calls, mutes, not voice or video) at `percent` (0 to 100) of their volume
/// on Desktop. The lowest any plugin holds wins.
#[must_use]
pub fn sound_volume(percent: u8) -> String {
   format!("sound-volume-{percent}")
}

/// The `tweaks.take` name that ends the user and stream volume sliders at
/// `percent` (200 to 1000, by the hundred) on Desktop, where Discord's own end at
/// 200.
///
/// What Discord syncs stays at 200, and the highest any plugin holds wins.
#[must_use]
pub fn volume_boost(percent: u16) -> String {
   format!("volume-boost-{percent}")
}

/// Suppress a message's desktop alert on Windows x86-64.
///
/// Take this tweak in the message's `rewrite` handler, before Discord checks
/// for alerts.
#[must_use]
pub fn silence_alert(message: u64) -> String {
   format!("silence-alert-{message}")
}

/// Preferences for the next stream. The host validates the codec names.
#[must_use]
pub fn stream_codecs(video: &str, fallback: &str, audio: &str, force: bool) -> String {
   format!("stream-codecs:{video}:{fallback}:{audio}:{force}")
}

/// The `tweaks.take` name that stops Discord from encoding the video codecs in
/// `names` (`AV1`, `H265`, `H264`, `VP8`, `VP9`) for streams and cameras.
///
/// Everything else in Discord's list stays as it is. Every hold counts, and a
/// [`stream_codecs`] hold picks from what is left on. From loader
/// 2026.12.24.1700.
#[must_use]
pub fn stream_codecs_off(names: &[&str]) -> String {
   format!("stream-codecs-off:{}", names.join(","))
}

/// The `tweaks.take` name that sets Discord's go-idle timeout on Windows.
///
/// Discord goes idle after `minutes` without input, or never for 0. It goes
/// idle after 10 minutes on its own and this only puts that off, so 1 to 9 are
/// refused. The longest any plugin holds wins, with 0 longest.
#[must_use]
pub fn idle_timeout(minutes: u16) -> String {
   format!("idle-timeout-{minutes}")
}

names! {
   /// Host surface areas for `surfaces::call` and `surfaces::listen`.
   ///
   /// Grant `surfaces`. Arguments, answers and payloads are JSON; `presence` and `plugin-store`
   /// also need the `hooks` permission. An area or operation a host has not hooked answers
   /// `not-found-in-this-build`.
   Surface {
      Composer = "composer",
      Profile = "profile",
      Menus = "menus",
      Backdrop = "backdrop",
      Presence = "presence",
      PluginStore = "plugin-store",
      Audio = "audio",
      SettingsPages = "settings-pages",
      Reactions = "reactions",
      MessageBody = "message-body",
      Games = "games",
      Notices = "notices",
      Window = "window",
      Decorations = "decorations",
   }
}

names! {
   /// What a client draws of a [`Detail`], as `decorations` `supports` answers it.
   DecorationPart {
      /// Icons, italics, presses and a box at `message-content-markup`.
      ContentPieces = "content-pieces",
      Tooltip = "tooltip",
      /// On the buttons of a user panel: the label of one with a picture, and the lines after the
      /// first of one without an icon.
      PanelTooltip = "panel-tooltip",
      Stacked = "stacked",
      Before = "before",
      AfterTime = "after-time",
      Name = "name",
      NameColor = "name-color",
      ReplyName = "reply-name",
      MentionName = "mention-name",
      HideTag = "hide-tag",
      /// `cards` of a piece in a profile section.
      Cards = "cards",
      /// `images` of a piece at `channel-end` and `channel-start`.
      Images = "images",
      MediaBlur = "media-blur",
      /// [`DecorationsKind::Pin`] listeners.
      Pins = "pins",
      /// [`Pin::menu`] and [`DecorationsOp::PinMenu`].
      PinMenu = "pin-menu",
      /// `toggle` rows under a `secondary` button at [`Slot::GifPicker`] take several picks. The
      /// list stays open while they do, and the closed select says the button's label.
      GifMultiSelect = "gif-multi-select",
      /// `slider` on the rows of a `menus` [`MenusKind::Rows`] listener.
      MenuSliders = "menu-sliders",
      /// `image` rows also go on the menu of the picture open in the media viewer, whose context
      /// has `"viewer":true`.
      ViewerMenu = "viewer-menu",
      Badge = "badge",
      /// `versions` and `current` at `message-edits`.
      Versions = "versions",
      /// `background` at `author-name` in a message's header: the drawing's icon and text share a
      /// pill of that color, its text cut at 120 pixels.
      HeaderPill = "header-pill",
      /// [`DecorationsKind::HeaderMenu`] listeners.
      HeaderMenu = "header-menu",
      /// `filter: blur(5px) brightness(30%)` on `::text` and `::image` in element rules, off while
      /// the container around it paints with a whole percent of opacity.
      TextBlur = "text-blur",
      /// `opacity` at `message-row`.
      RowOpacity = "row-opacity",
      /// `ui.mount-in-box` and [`DecorationsKind::Box`] listeners.
      Boxes = "boxes",
      /// Boxes named `file-card-{message}-{file}`, at the foot of the cards
      /// of files in messages.
      FileCards = "file-cards",
      /// [`DecorationsKind::ForwardDialog`] listeners.
      ForwardDialog = "forward-dialog",
   }
}

/// What `decorations` `supports` answered, nothing where it was refused.
#[derive(Clone, Debug, Default)]
pub struct DecorationParts(String);

impl DecorationParts {
   #[must_use]
   pub const fn new(answer: String) -> Self {
      Self(answer)
   }

   #[must_use]
   pub fn has(&self, part: DecorationPart) -> bool {
      self.0.split('"').any(|name| name == part.name())
   }
}

/// Args of `decorations` `detail`, which [`Self::json`] writes.
#[derive(Clone, Copy, Debug, Default)]
#[expect(
   clippy::struct_excessive_bools,
   reason = "each is a switch of its own"
)]
pub struct Detail<'a> {
   pub pieces:          &'a [PieceDetail<'a>],
   pub before:          bool,
   pub after_time:      bool,
   pub name:            Option<&'a str>,
   pub reply_name:      Option<&'a str>,
   pub mention_name:    Option<&'a str>,
   pub name_color:      Option<&'a str>,
   pub hide_tag:        bool,
   pub blur:            Option<u16>,
   /// Text on a channel row draws as Discord's number badge, white on the
   /// first piece's color.
   pub badge:           bool,
   pub background:      Option<&'a str>,
   pub border:          Option<&'a str>,
   /// The earlier versions of a `message-edits` drawing as runs of markdown, drawn instead of its
   /// pieces where `supports` has [`DecorationPart::Versions`].
   pub versions:        &'a [Vec<Run>],
   /// The message's own text as runs, drawn in place of it with `versions`.
   pub current:         &'a [Run],
   /// At `message-media`, the attachments it is about alone, each by its id and by its place
   /// among the message's from 0. Empty is all of the message's pictures.
   pub only:            &'a [u64],
   /// Draws the box of a `message-content-markup` drawing as wide as its content.
   pub chip:            Option<Chip>,
   /// At `message-row`, how opaque the message is in percent, and under the pointer.
   pub opacity:         Option<[u8; 2]>,
}

/// The sizes of a small box under a message, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Chip {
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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
   pub text:  String,
   /// A theme color's name or `#rrggbb`, which also washes over its emojis.
   pub color: Option<&'static str>,
}

impl Run {
   #[must_use]
   pub fn plain(text: &str) -> Self {
      Self {
         text:  text.to_owned(),
         color: None,
      }
   }

   /// `runs` as `ui.node.create-version-text` takes them.
   #[must_use]
   pub fn list(runs: &[Self]) -> String {
      let runs = runs
         .iter()
         .map(|run| {
            let mut out = Fields::default();
            out.text("text", Some(&run.text));
            out.text("color", run.color);
            out.end()
         })
         .collect::<Vec<_>>();
      format!("[{}]", runs.join(","))
   }
}

/// One piece of a [`Detail`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PieceDetail<'a> {
   pub tooltip: Option<&'a str>,
   pub stacked: bool,
   pub italic:  bool,
   /// A theme color's name, `#rrggbb`, or at `voice-user` `role` for the person's role color
   /// while `role-color-voice-users` is on.
   pub color:   Option<&'a str>,
   pub press:   Option<&'a str>,
   /// The profile cards a section's piece shows on, all without any.
   pub cards:   &'a [ProfileCard],
   /// Addresses of pictures drawn round before its icons, in channel rows.
   pub images:  &'a [&'a str],
   /// How many percent as opaque its text is, from 1 to 100. This and `italic` go for texts drawn
   /// in lines of their own, as in a message's header, and `italic` also for markup.
   pub opacity: Option<u8>,
}

names! {
   /// Where a profile section draws.
   ProfileCard {
      Popout = "popout",
      /// The full profile.
      Modal = "modal",
      /// The panel beside a direct message.
      Sidebar = "sidebar",
   }
}

impl Detail<'_> {
   #[must_use]
   pub fn json(&self) -> String {
      let mut out = Fields::default();
      if !self.pieces.is_empty() {
         let pieces = self.pieces.iter().map(PieceDetail::json).collect::<Vec<_>>();
         out.raw("pieces", &format!("[{}]", pieces.join(",")));
      }
      out.flag("before", self.before);
      out.flag("afterTime", self.after_time);
      out.text("name", self.name);
      out.text("replyName", self.reply_name);
      out.text("mentionName", self.mention_name);
      out.text("nameColor", self.name_color);
      out.flag("hideTag", self.hide_tag);
      if let Some(blur) = self.blur {
         out.raw("blur", &blur.to_string());
      }
      out.flag("badge", self.badge);
      out.text("background", self.background);
      out.text("border", self.border);
      if !self.versions.is_empty() {
         let versions = self.versions.iter().map(|runs| Run::list(runs)).collect::<Vec<_>>();
         out.raw("versions", &format!("[{}]", versions.join(",")));
      }
      if !self.current.is_empty() {
         out.raw("current", &Run::list(self.current));
      }
      if !self.only.is_empty() {
         let only = self.only.iter().map(u64::to_string).collect::<Vec<_>>();
         out.raw("only", &format!("[{}]", only.join(",")));
      }
      if let Some(chip) = self.chip {
         let [tall, wide] = chip.padding;
         out.raw(
            "chip",
            &format!(
               r#"{{"text":{},"icon":{},"gap":{},"padding":[{tall},{wide}],"above":{}}}"#,
               chip.text, chip.icon, chip.gap, chip.above
            ),
         );
      }
      if let Some([still, hovered]) = self.opacity {
         out.raw("opacity", &format!("[{still},{hovered}]"));
      }
      out.end()
   }
}

impl PieceDetail<'_> {
   fn json(&self) -> String {
      let mut out = Fields::default();
      out.text("tooltip", self.tooltip);
      out.flag("stacked", self.stacked);
      out.flag("italic", self.italic);
      out.text("color", self.color);
      out.text("press", self.press);
      if !self.cards.is_empty() {
         let cards = self
            .cards
            .iter()
            .map(|card| format!("\"{}\"", card.name()))
            .collect::<Vec<_>>();
         out.raw("cards", &format!("[{}]", cards.join(",")));
      }
      if !self.images.is_empty() {
         let images = self.images.iter().map(|url| quoted(url)).collect::<Vec<_>>();
         out.raw("images", &format!("[{}]", images.join(",")));
      }
      if let Some(opacity) = self.opacity {
         out.raw("opacity", &opacity.to_string());
      }
      out.end()
   }
}

/// One picture of a [`Pin`]'s icon, SVG source, in the pin's own color without one.
#[derive(Clone, Copy, Debug)]
pub struct PinLayer<'a> {
   pub svg:   &'a str,
   pub color: Option<&'a str>,
}

/// Where a [`Pin`] goes in its box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PinPlace {
   Start,
   #[default]
   End,
   /// Over it, [`Pin::inset`] from its edges.
   Over,
}

/// Options of a [`DecorationsKind::Pin`] listener, which [`Self::json`] writes.
#[derive(Clone, Copy, Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "one flag per option of the pin")]
pub struct Pin<'a> {
   /// The box's name in Discord, or how it starts and a `*`.
   pub on:         &'a str,
   /// One it has to be in, written the same way.
   pub under:      Option<&'a str>,
   /// Ids of what it may be about, of which one has to be in the names or beside them. Empty is
   /// any.
   pub ids:        &'a [u64],
   /// Ids of which none may be there.
   pub without:    &'a [u64],
   /// Hosts of which one has the link of what the box shows, which only the GIF picker's
   /// `gif-result` tells, and on Windows so far. Empty is any.
   pub hosts:      &'a [&'a str],
   pub place:      PinPlace,
   /// Pixels from the top, right, bottom and left.
   pub inset:      [Option<f32>; 4],
   /// Takes all of the room `inset` leaves over the box.
   pub fill:       bool,
   /// The side of the icon in pixels, 20 without one.
   pub size:       Option<f32>,
   /// Above and below, then beside.
   pub padding:    [f32; 2],
   pub radius:     f32,
   /// Drawn over each other as one.
   pub icon:       &'a [PinLayer<'a>],
   pub text:       Option<&'a str>,
   /// The text's font weight, 500 without one.
   pub weight:     Option<f32>,
   /// A theme color's name or `#rrggbb`, as `background` and those of `icon`. It is that many
   /// percent as opaque with `/45` after it.
   pub color:      Option<&'a str>,
   pub background: Option<&'a str>,
   /// Makes `background` a gradient from the bottom up, by two pairs of a share of the way and how
   /// opaque it is there.
   pub fade:       Option<[[f32; 2]; 2]>,
   /// How opaque `background` is, from 0 to 1, and how opaque under the pointer.
   pub alpha:      Option<f32>,
   pub hover:      Option<f32>,
   /// A line around it, by its color and how opaque that is.
   pub border:     Option<(&'a str, f32)>,
   /// How wide that line is in pixels, 1 without one and in older clients.
   pub line:       Option<f32>,
   /// Pixels between the icon and the text.
   pub gap:        f32,
   /// Its height in pixels, with what it holds in the middle.
   pub height:     Option<f32>,
   /// The text's size in pixels, 12 without one.
   pub text_size:  Option<f32>,
   /// Puts it, [`PinPlace::Over`] the box, in one row with the pins of the same `inset` that have
   /// this too, in the order they came and so many pixels apart. An older client draws them over
   /// each other.
   pub row:        Option<f32>,
   /// What the box itself is filled with, a color as above.
   pub paint:      Option<&'a str>,
   pub tooltip:    Option<&'a str>,
   /// Whether presses are the pin's, and not of what is under it.
   pub press:      bool,
   /// Whether presses with the right button on the box are the pin's, whose event then says
   /// `"menu":true`. [`DecorationsOp::PinMenu`] opens one there.
   pub menu:       bool,
   /// As `menu`, for presses on the pin alone.
   pub right:      bool,
   /// Leaves the whole box out.
   pub hide:       bool,
}

impl Pin<'_> {
   #[must_use]
   pub fn json(&self) -> String {
      let mut out = Fields::default();
      out.text("on", Some(self.on));
      out.text("under", self.under);
      for (name, ids) in [("ids", self.ids), ("without", self.without)] {
         if !ids.is_empty() {
            let ids = ids.iter().map(|id| format!("\"{id}\"")).collect::<Vec<_>>();
            out.raw(name, &format!("[{}]", ids.join(",")));
         }
      }
      if !self.hosts.is_empty() {
         let hosts = self.hosts.iter().map(|host| format!("\"{host}\"")).collect::<Vec<_>>();
         out.raw("hosts", &format!("[{}]", hosts.join(",")));
      }
      out.text("place", match self.place {
         PinPlace::Start => Some("start"),
         PinPlace::End => None,
         PinPlace::Over => Some("over"),
      });
      let mut inset = Fields::default();
      for (side, px) in ["top", "right", "bottom", "left"].into_iter().zip(self.inset) {
         if let Some(px) = px {
            inset.raw(side, &px.to_string());
         }
      }
      out.raw("inset", &inset.end());
      out.flag("fill", self.fill);
      if let Some(size) = self.size {
         out.raw("size", &size.to_string());
      }
      let [tall, wide] = self.padding;
      out.raw("padding", &format!("[{tall},{wide}]"));
      out.raw("radius", &self.radius.to_string());
      let icon = self
         .icon
         .iter()
         .map(|layer| {
            let mut out = Fields::default();
            out.text("svg", Some(layer.svg));
            out.text("color", layer.color);
            out.end()
         })
         .collect::<Vec<_>>();
      out.raw("icon", &format!("[{}]", icon.join(",")));
      out.text("text", self.text);
      if let Some(weight) = self.weight {
         out.raw("weight", &weight.to_string());
      }
      out.text("color", self.color);
      out.text("background", self.background);
      if let Some([[from, low], [to, high]]) = self.fade {
         out.raw("fade", &format!("[[{from},{low}],[{to},{high}]]"));
      }
      for (name, number) in [
         ("alpha", self.alpha),
         ("hover", self.hover),
         ("height", self.height),
         ("text_size", self.text_size),
         ("line", self.line),
         ("row", self.row),
         ("gap", Some(self.gap).filter(|gap| *gap > 0.0)),
      ] {
         if let Some(number) = number {
            out.raw(name, &number.to_string());
         }
      }
      if let Some((color, share)) = self.border {
         out.raw("border", &format!("[{},{share}]", quoted(color)));
      }
      out.text("paint", self.paint);
      out.text("tooltip", self.tooltip);
      out.flag("press", self.press);
      out.flag("menu", self.menu);
      out.flag("right", self.right);
      out.flag("hide", self.hide);
      out.end()
   }
}

/// Where a [`BoxPlace`]'s nodes go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoxSide {
   /// Before what the box holds.
   Start,
   /// After that.
   #[default]
   End,
   /// In its place.
   Replace,
   /// Out of the box, right after it. On x86-64 so far.
   After,
   /// Over the row the box is in, for a row at the foot of what holds it but
   /// for [`BoxPlace::below`] boxes. On x86-64 so far.
   Above,
}

/// The box of Discord's that `ui.mount-in-box` draws nodes in, for clients whose
/// [`DecorationsOp::Supports`] has [`DecorationPart::Boxes`].
#[derive(Clone, Copy, Debug, Default)]
pub struct BoxPlace<'a> {
   /// The box's name in Discord, or how it starts and a `*`.
   pub on:         &'a str,
   /// One it has to be in, written the same way.
   pub under:      Option<&'a str>,
   /// Ids of what it may be about, of which one has to be in the names or beside them. Empty is
   /// any.
   pub ids:        &'a [u64],
   /// Ids of which none may be there.
   pub without:    &'a [u64],
   pub side:       BoxSide,
   /// How many boxes come after the row, for [`BoxSide::Above`].
   pub below:      u8,
   /// Has a row wrap, with the nodes on a line of their own.
   pub wrap:       bool,
   /// Pixels above the nodes, and to their left.
   pub margin:     [f32; 2],
   /// How high the box itself gets before it scrolls.
   pub max_height: Option<f32>,
}

impl BoxPlace<'_> {
   #[must_use]
   pub fn json(&self) -> String {
      let mut out = Fields::default();
      out.text("on", Some(self.on));
      out.text("under", self.under);
      for (name, ids) in [("ids", self.ids), ("without", self.without)] {
         if !ids.is_empty() {
            let ids = ids.iter().map(|id| format!("\"{id}\"")).collect::<Vec<_>>();
            out.raw(name, &format!("[{}]", ids.join(",")));
         }
      }
      out.text("side", match self.side {
         BoxSide::Start => Some("start"),
         BoxSide::End => None,
         BoxSide::Replace => Some("replace"),
         BoxSide::After => Some("after"),
         BoxSide::Above => Some("above"),
      });
      if self.below > 0 {
         out.raw("below", &self.below.to_string());
      }
      out.flag("wrap", self.wrap);
      let [top, left] = self.margin;
      out.raw("margin", &format!("[{top},{left}]"));
      if let Some(height) = self.max_height {
         out.raw("max_height", &height.to_string());
      }
      out.end()
   }
}

/// The ids a press on a [`Pin`] came with.
#[must_use]
pub fn pin_ids(payload: &str) -> Vec<u64> {
   payload
      .split_once("\"ids\":[")
      .and_then(|(_, rest)| rest.split_once(']'))
      .map_or_else(Vec::new, |(ids, _)| {
         ids.split('"').filter_map(|id| id.parse().ok()).collect()
      })
}

/// A JSON object's fields as they are written, unset ones left out.
#[derive(Default)]
struct Fields(String);

/// `text` as a JSON string.
fn quoted(text: &str) -> String {
   let mut value = String::from('"');
   for c in text.chars() {
      match c {
         '"' | '\\' => value.extend(['\\', c]),
         c if c < ' ' => value.extend(format!("\\u{:04x}", u32::from(c)).chars()),
         c => value.push(c),
      }
   }
   value.push('"');
   value
}

impl Fields {
   fn raw(&mut self, key: &str, value: &str) {
      if !self.0.is_empty() {
         self.0.push(',');
      }
      self.0.extend(["\"", key, "\":", value]);
   }

   fn flag(&mut self, key: &str, on: bool) {
      if on {
         self.raw(key, "true");
      }
   }

   fn text(&mut self, key: &str, text: Option<&str>) {
      let Some(text) = text else {
         return;
      };
      self.raw(key, &quoted(text));
   }

   fn end(self) -> String {
      format!("{{{}}}", self.0)
   }
}

names! {
   /// `decorations` operations for `surfaces::call`, which say more about what a decorator draws
   /// than `ui.rendered` can.
   DecorationsOp {
      /// Args `null`, answers the parts of `detail` this client draws, some of `["tooltip",
      /// "stacked", "before", "after-time", "content-pieces", "name", "name-color",
      /// "reply-name", "mention-name", "hide-tag", "media-blur"]`, and `"pins"` where it draws
      /// those. What it leaves out draws as if it was not said. Desktop, and the ones about names
      /// and `media-blur` so far on x86-64 only.
      Supports = "supports",
      /// Only inside `render`. Args `{pieces?, before?, afterTime?, name?, replyName?,
      /// mentionName?, nameColor?, hideTag?, blur?, background?, border?}`, answers `null`, for the drawing `render`
      /// is about to return, which may then have no pieces. Colors are a theme color's name, like
      /// `text-muted`, or `#rrggbb`.
      ///
      /// `pieces` are `{tooltip?, stacked?, italic?, color?, press?}` by the drawing's own, in
      /// order: `stacked` draws a piece's icons over each other as one, and a click on a piece
      /// with `press` answers that text to `pressed`. `italic` and `press` are for
      /// `message-content-markup`, whose pieces' icons draw in front of their text, with
      /// `background` and `border` a box around them all like an embed's.
      ///
      /// At `message-header` and `member-list`, `before` draws ahead of the author's name, `name`
      /// in place of it and `nameColor` in place of its color, a role's included. `replyName`,
      /// `mentionName` and `hideTag`, which leaves out Discord's own tag, are for
      /// `message-header`. A mention keeps the name its message was first drawn with.
      ///
      /// At `message-media`, `blur` blurs the message's pictures by that many pixels in place of
      /// drawing them gray, each until the pointer is on it.
      ///
      /// `afterTime` draws the pieces' text right after a message's time, in the time's own type
      /// and color, at `message-header`, `message-mark` and `author-name`. Compact mode has its
      /// time before the name, so there it stays after the name. A message without a header
      /// draws none of it.
      Detail = "detail",
      /// Only inside `message-clicked`. Args `null`, answers the `press` of the piece the click
      /// landed on, or `null` for none.
      Pressed = "pressed",
      /// Args `{rows: [{id, label, danger?, disabled?, keep?, icon?, checked?, line?, children?}]}`, answers
      /// `null`: opens a menu at the last press on a [`Pin`] or for a [`DecorationsKind::HeaderMenu`]
      /// listener, or changes the rows of the one open; `keep` leaves it open on a press. A row
      /// with `children`, rows of its own, shows them in a menu beside it. Desktop.
      PinMenu = "pin-menu",
   }
}

names! {
   /// `decorations` event kinds for `surfaces::listen`.
   DecorationsKind {
      /// Event: payload `{names, ids}` for a press on it, the names of the boxes from the one it
      /// has to be in down to its own, and the ids in and beside them, with `"menu":true` for one
      /// with the right button and the `row` pressed for its menu. Options: a [`Pin`], which is on
      /// Discord's box of that name for as long as this listens.
      Pin = "pin",
      /// Event: payload `{message, user?}` for a press with the right button on what this plugin
      /// drew in a message's header, `user` where it drew after their name, with `"menu":true`,
      /// and the `row` pressed in the menu [`DecorationsOp::PinMenu`] opens there. Options `null`.
      HeaderMenu = "header-menu",
      /// Event: payload `{names, ids}` as of `pin`, once a box that wasn't there comes on screen,
      /// and again when many others did since. Options `{on, under?}`, as in a [`Pin`].
      Box = "box",
      /// Event: payload `{channel, message, picked}` as the forward dialog opens on a message of
      /// `channel`, with `picked` when it was opened for only some of what is on it. Either is
      /// `null` where there is none, `message` for a forward of something else. Options `null`. On
      /// x86-64 Windows so far.
      ForwardDialog = "forward-dialog",
   }
}

names! {
   /// `composer` operations for `surfaces::call`.
   ComposerOp {
      /// Args `{}`, answers `{channel, text, selection: [start, end], editing: bool, thread: bool,
      /// reply: {message, author} | null}`. `reply` is what an open reply answers, `null` too where
      /// this build can't tell.
      GetDraft = "get-draft",
      /// Args `{text, selection?: [start, end]}`, answers `null`.
      SetDraft = "set-draft",
      /// Args `{start, end, text}`, answers `null`.
      ReplaceRange = "replace-range",
      /// Args `{text}`, answers `null`.
      Insert = "insert",
      /// Args `{text: string|null, tone?: "normal"|"warning"|"caution"|"danger"|"brand", color?}`
      /// or `{parts: [{text, tone?, color?}]}` for a line in several colours, answers `null`.
      /// `caution` is orange and `color` a 0xRRGGBB in place of the tone. `place` `"inside"`
      /// draws it in the box's bottom right corner with nothing behind it, else (`"over"`) it
      /// sits on a panel over the box. `caution`, `brand`, `color`, `parts` and `place` are from
      /// loader 2026.12.25.1200; older ones refuse the new tones and show `text` over the box.
      SetOverlay = "set-overlay",
      /// Args `{open: false}` to close the reply open in the box, or `{mention: bool}` to switch
      /// whether it pings, answers `null`. From loader 2026.12.25.1200, x86-64 Desktop only.
      SetReply = "set-reply",
      /// Args `{tag, text, ms?}`, answers `null`. Holds a tooltip with `text` open over the plugin's
      /// own button in `composer-actions` or `account-actions` whose node has `tag`, for `ms`
      /// (2000 unless given, 10000 at most). An empty `text` closes it. From loader
      /// 2026.12.25.1200.
      HoldTooltip = "hold-tooltip",
      /// Args `{tag, text, color?}`, answers `null`. Draws `text` after the icon of the plugin's own
      /// button in `composer-actions` or `account-actions` whose node has `tag`, as part of the
      /// button, in `color` (`0xRRGGBB`) or the icon's own. An empty `text` takes it off.
      SetButtonText = "set-button-text",
      /// Args `{id, label, icon?, clips?: bool, uploads?: {"<upload>": {label?, icon?}}}`, answers
      /// `null`. A button before Discord's own on the card of each file waiting to be sent, or only
      /// of each clip with `clips`. `icon` is a Mana icon and `label` its tooltip, which `uploads`
      /// can set apart for one file. `{id, label: null}` takes it off again. It shows while the
      /// plugin listens for `upload-button`. From loader 2026.12.25.1200, x86-64 Desktop only.
      SetUploadButton = "set-upload-button",
      /// Args `{}`, answers `[{upload, clip: bool}]`, the files waiting to be sent in the order of
      /// their cards, still those last shown once they are sent. From loader 2026.12.25.1200,
      /// x86-64 Desktop only.
      Uploads = "uploads",
      /// Args `{}`, answers `{files, stickers, voice, forward, reply, poll}` of the message
      /// `messages-handler.on-send` is asked about, the first two counts and the rest whether it is
      /// one, and `null` outside of it. Desktop.
      Sending = "sending",
      /// Args `{channel}`, answers `[{name, size, file: string|null}]`, the attachments of the
      /// message `messages-handler.on-send` is asked about, and `null` outside of it. `file` is
      /// what `read-file` takes, `null` with its size where the file is not on this computer, like
      /// a picture pasted from memory. Needs the `files` grant. So far on Windows, x86-64.
      SendingFiles = "sending-files",
      /// Args `{file, offset, length}`, answers up to 4 MiB of a file of `sending-files` in
      /// base64, empty at its end. Fails once the file changed. Needs the `files` grant.
      ReadFile = "read-file",
      /// Args `{words: [string]}`, up to 32 of them, answers `null`: teaches Discord's own
      /// spellcheck the words it doesn't know, as "Add to Dictionary" does.
      /// [`ComposerKind::SpellChanged`] tells which. So far on Windows, x86-64.
      SpellLearn = "spell-learn",
      /// The same to have it forget the words it was taught.
      SpellUnlearn = "spell-unlearn",
      /// Args `{id, keys: string|null}`, answers `null`.
      SetHoldShortcut = "set-hold-shortcut",
      /// Args `{}`, answers `null`: closes the edit of a message that has the focus, without saving
      /// it, as Escape does. x86-64 desktops and macOS.
      EndEdit = "end-edit",
      /// Args `{items: [string]|null, selected?, title?}`, answers `null`.
      SetPopup = "set-popup",
      /// Args `{chips: [{text, kind?: "plain"|"primary"|"fix"|"literal"|"undo", hint?, tooltip?}]|null,
      /// place?: "left"|"right"|"center"|"word", anchor?}`, answers `null`. A row of chips
      /// over the box that takes no keys; presses arrive as `popup` events. With
      /// `word` the highlighted chip sits over the end of `anchor`, the text of
      /// the caret's line up to the middle of the word.
      SetStrip = "set-strip",
      /// Args `{start, text, ms?}`, answers `null`. A bar in the link color under `text` where it
      /// stands at `start` in the draft, which stays for `ms` (2600 unless given, 10000 at most)
      /// and fades over its last 40%. Not shown with Reduced Motion. x86-64 Desktop only.
      SetMark = "set-mark",
      /// Args `{page, pages}`, answers `null`. Discord's page picker with a
      /// close button, centred over the box; `pages: null` closes it. Presses
      /// arrive as `popup` events `{action: "page", page}` and
      /// `{action: "page-close"}`, the latter also for a press anywhere else.
      SetPager = "set-pager",
   }
}

names! {
   /// `composer` event kinds for `surfaces::listen`.
   ComposerKind {
      /// Event: payload as `get-draft` answers.
      ///
      /// With the options `{"fields": "all"}` this and [`Self::Key`] are also told of the other text
      /// boxes people write in, and with `{"fields": [name, ..]}` this one only of the boxes with
      /// those names, focused or not. Such a payload has `field: {id, name, names, focused}`, and
      /// `id` as the argument `field` has `get-draft`, `set-draft`, `replace-range`, `set-strip`
      /// and `set-popup` act on that box. One that lost the focus is told of once more with
      /// `focused: false`. x86-64 Desktop only.
      DraftChanged = "draft-changed",
      /// Filter: payload `{key, ctrl, shift, alt, meta, text}`, answer `{handled: bool}`.
      Key = "key",
      /// Filter: payload `{channel, text, html?}`, answer `{text} | {cancel: true}`.
      Paste = "paste",
      /// Filter: payload `{prefix, query, items: [{kind, id, name}]}`, answer `{items}`.
      Autocomplete = "autocomplete",
      /// Filter, for an `@time` suggestion Discord has no rows for: payload `{query}`, what follows
      /// `@time:`, answer `{rows: [{label, insert, note?} | {line: true}]}`. `insert` is what
      /// picking the row types, `note` stands beside it, and `line` parts two groups. From loader
      /// 2026.12.25.1200, on x86-64 Desktop builds whose `@time` suggestions are found.
      TimeMention = "time-mention",
      /// Filter, as a reply opens and before it shows: payload `{channel, message, author,
      /// shift: bool, mention: bool, toggle: bool}`, `mention` whether it would ping and `toggle`
      /// whether the reply bar would show the switch for that. Answer `{mention?, toggle?}`.
      /// Switching the ping by hand asks nothing. From loader 2026.12.25.1200, x86-64 Desktop only.
      Reply = "reply",
      /// Event, to the owning plugin only: payload `{button, tag, mouse: "right"|"middle", channel,
      /// place, message}`. Without options it is for buttons in `composer-actions` and
      /// `account-actions`. Options `{place: "composer"|"account"|"header"|"message"}` (from loader
      /// 2026.12.25.1200) pick one, `message` being those of `add-message-button`, whose `message`
      /// the button was over. `open-button-menu` opens at a button right-clicked this way.
      ButtonContext = "button-context",
      /// Event, to the owning plugin only: payload `{id, upload, clip: bool}`, a press on a button of
      /// `set-upload-button`. From loader 2026.12.25.1200, x86-64 Desktop only.
      UploadButton = "upload-button",
      /// Event, to the owning plugin only, with the options `{label, margin?}`: draws a button of
      /// that text before Save in Discord's own custom status dialog, `margin` pixels from what is
      /// left of it. A press arrives as `{text, emoji: {id: string|null, name}|null,
      /// clearAfter: "TODAY"|ms|null}`, what the dialog holds. x86-64 Desktop only.
      CustomStatus = "custom-status",
      /// Event: payload `{channel}`.
      SendContext = "send-context",
      /// Event: payload `{id, down: bool}`.
      Hold = "hold",
      /// Event: payload `{action: "pick", index, item} | {action: "dismiss"}`,
      /// or `{action: "chip"|"context", index, item}` for a strip chip pressed or
      /// right-clicked.
      Popup = "popup",
      /// Event: payload `{open: bool}`, as the GIF picker opens and within a second of its going.
      GifPicker = "gif-picker",
      /// Event, to the plugin that asked only: payload `{forgot: bool, words: [string], running:
      /// bool}`, the words `spell-learn` taught or `spell-unlearn` took back. Those Discord knew, or
      /// was never taught, are not among them. `running` is false where no spellcheck runs, which
      /// leaves the rest undone.
      SpellChanged = "spell-changed",
   }
}

names! {
   /// `profile` operations for `surfaces::call`.
   ProfileOp {
      /// Has Discord's badge window show another tier of the badge it is open on. Args
      /// `{tile: "<id>"}`, the last id of a press on a [`Pin`] on one of the window's
      /// `badge-tier` boxes, answers `{key, owned}`: which tier that is. Args `{key, text?}`,
      /// answers `null`: shows the tier with that `key` as if it was unlocked, with `text` in place
      /// of when it was, until the window closes. Args `{}`: back to what Discord shows. Needs a
      /// `badge-shown` listener. Desktop, so far on x86-64.
      ShowBadgeTier = "show-badge-tier",
      /// Args `{user, guild?}`, answers `null`.
      Open = "open",
      /// Args `{user?}`, answers `null`.
      Refresh = "refresh",
      /// Args `null`, answers the `place`s this build draws buttons at, like
      /// `["row", "banner", "name"]`. Older hosts refuse it as invalid.
      Places = "places",
      /// Args `{id, open?, width?, side?, title?: {dot?, text, count?, buttons?: [{id, icon, tooltip?, closes?}]},
      /// rows?: [{user, image, label}], pills?: [{color?, label, tooltip?}], note?, more?}`,
      /// answers whether the popout is showing. `open` puts it next to the last
      /// role or button pressed (`side` `"right"` or `"below"`); without it the
      /// call only updates the popout of the same `id`. A row opens its user's
      /// profile; a title button arrives as `pressed` with `what` `"popout"`.
      Popout = "popout",
      /// Args `{rows}` like [`MenusOp::ServerMenu`], answers `null`: opens a menu where a pill or
      /// square of [`ProfileKind::Buttons`] was last pressed, or changes the rows of the one open.
      /// A row arrives as `pressed` with `what` `"menu"`, the button's `id`, the `user` and `row`.
      Menu = "menu",
      /// Args `{title, empty, lines: [{label, tip}], items: [{label, kind: "role"|"user"|"owner",
      /// id?, color?, image?, on?: [line], off?: [line]}]}`, answers `null`. Opens a window with
      /// the items down the left and the picked one's lines beside them, ticked where `on` names
      /// their place in `lines` and crossed where `off` does. `empty` shows when there are no items.
      Details = "details",
      /// Args `{url}` or `{data}`, a web address or a PNG, JPEG, GIF, WebP or AVIF file of at most
      /// 10 MiB in base64, answers `{id}`: a name to put where a person's `avatar` or `banner`
      /// hash goes, which draws that picture everywhere. The same picture always has the same
      /// one, and it is kept until it is forgotten. A `url` needs the `http` grant. From loader
      /// 2026.12.25.1200, desktop only.
      Picture = "picture",
      /// Args `{id}`, answers `{url}`, `{mime, data}` or `null`: what [`Self::Picture`] kept.
      ReadPicture = "read-picture",
      /// Args `{id}`, answers `null`.
      ForgetPicture = "forget-picture",
   }
}

names! {
   /// `profile` event kinds for `surfaces::listen`.
   ProfileKind {
      /// Event: payload `{tiers: [{key, owned}], tiles, shows, picked, owned, own}`, once Discord's
      /// badge window shows a badge, or another one. `shows` is the key of the tier Discord shows by
      /// itself, `picked` the one [`ProfileOp::ShowBadgeTier`] had it show before, and `own` is
      /// whether the badge is yours. `tiles` is empty at first: the event comes again once the tiers
      /// are laid out, with the id of each one's `badge-tier` box. Desktop, so far on x86-64.
      BadgeShown = "badge-shown",
      /// Filter: payload `{user, guild?}`, answer `[{title, lines: [markup]}]`.
      Sections = "sections",
      /// Filter: payload `{user, guild?}`, answer
      /// `[{id, title, lines: [markup]}]`, or `[{id, title, items: [{id, title, subtitle?, icon?}],
      /// empty?}]` for a tab of rows in the full profile's own tab bar, after Discord's. `icon` is
      /// an image URL, and `empty` shows when there are no items.
      Tabs = "tabs",
      /// Filter: payload `{user, guild}`, answer
      /// `[{text?, roles?: [{name, color?}], more?: {text, tooltip?}}]`, a line under that server
      /// in the profile's mutual servers.
      ServerRows = "server-rows",
      /// Filter: payload `{user, guild?}`, answer
      /// `[{id, label, icon?, place?, swatch?, corner?, tooltip?, surfaces?, size?, gap?, italic?,
      /// opacity?, images?, more?, note?, disabled?, tooltip_text?, tooltip_icons?, picture?,
      /// picture_light?}]`.
      /// `place` is `"row"` (default, a button under the card), `"banner"` (a
      /// small pill on the banner's `corner`, `"left"`, `"right"` or
      /// `"bottom-right"`), `"name"` (a bare icon `size` pixels large in a
      /// wrapping row under the name, `gap` pixels from the next, drawn like
      /// `"banner"` where [`ProfileOp::Places`] leaves it out) or
      /// `"actions"` (a square icon button after the full profile's More
      /// button) or `"roles"` (an icon button after the last role pill, `icon`
      /// an SVG document); `swatch` is a 0xRRGGBB colour dot drawn in place of the
      /// icon; `tooltip` shows above a pill or square on hover; `surfaces`
      /// limits a pill or square to the `"popout"`, `"modal"` (full profile)
      /// and/or `"sidebar"` (DM panel) cards, all when absent. `italic` slants the label of a
      /// pill, which is `opacity` percent as opaque. `"card"` is a card under the profile, as wide
      /// as it: `label` with the round pictures `images` after it, the last one dimmed under
      /// `more`, or without any `note` at its other end; `disabled` takes its press. It says
      /// `"what":"button"` when pressed, and an older host draws a button for it.
      /// `tooltip_text` and `tooltip_icons`, SVG sources or `"verified"`, are the
      /// tooltip of an icon under the name in place of `tooltip`. `picture`, the
      /// path of one of the client's own `platforms/*.svg`, is drawn there in its
      /// colours in place of `icon`, `picture_light` on a light theme.
      /// With the option `banner_color: true` the payload also has `banner_color`, the 0xRRGGBB
      /// Discord filled the banner with once it was drawn, and the filter runs
      /// again when that changes.
      Buttons = "buttons",
      /// Filter: payload `{user, guild?}`, answer `[{id, label, danger?, icon?, color?}]`, `icon` and `color` as on
      /// a `menus` row.
      OverflowRows = "overflow-rows",
      /// Filter: payload `{user, guild?}`, answer `[{icon, tooltip?, color?}]`, `color` as 0xRRGGBB.
      NicknameIcons = "nickname-icons",
      /// Filter: payload `{user, badge, tooltip}`, answer `{tooltip}`.
      BadgeTooltip = "badge-tooltip",
      /// Event: payload `{what: "button"|"tab-item"|"overflow"|"badge"|"role"|"avatar"|"banner"|"popout", id, user, guild?, mouse?}`,
      /// `mouse` `"left"` or `"right"` for buttons. Options `{badges: [id]}` take the presses
      /// of the badges with those ids over: only the event comes, and what Discord opens stays
      /// closed. `not-found-in-this-build` where badge presses aren't hooked.
      Pressed = "pressed",
   }
}

names! {
   /// `menus` operations for `surfaces::call`.
   MenusOp {
      /// Args `{}`, answers `[target]`.
      Targets = "targets",
      /// Args `{id, label, icon, unread?, selected?, badge?: {text, color, dark?}}` or `{id, remove: true}`, answers `null`: a button right under Home that looks like a server's, `icon` SVG source, `label` its tooltip and `color` 0xRRGGBB. Needs a `server-button` listener first; goes when that stops.
      ServerButton = "server-button",
      /// Args `{id, rows: [{id, label, danger?, disabled?, keep?, icon?, checked?, line?, children?}]}`, answers `null`: opens a menu where the button `id` was last pressed, or changes the rows of the one open; `keep` leaves it open on a press. `children` are the rows of a submenu, one level deep, and a press on one says its own `id`, so keep those apart. This and the other menus of rows have it since [`ProfileOp::Menu`].
      ServerMenu = "server-menu",
      /// Args `{tabs: [{id, label, icon: {url?, letters?, svg?, color?}, kind?, compact?, number?, badge?: {text, mention?}, typing?, status?}], selected, marks?: [{id, label, icon, folder?, inside?, active?, badge?}], starred?, ...}` or `{remove: true}`, answers `null`: a browser-like bar of tabs over the chat, with a row of bookmarks under them when `marks` is given. Needs a `tab-bar` listener first; goes when that stops.
      TabBar = "tab-bar",
      /// Args `{id, rows}` like `server-menu`, answers `null`: opens a menu where the bar was last pressed.
      TabMenu = "tab-menu",
   }
}

names! {
   /// `menus` event kinds for `surfaces::listen`.
   MenusKind {
      /// Filter: payload `{target, context}  (options: {target, emoji?})`, answer `[{id, label, danger?, checked?, radio?, icon?, after?, before?, group?, alone?, order?, color?, slider?: {min, max, value, decimals?, unit?}, children?: [{id, label, danger?, checked?, radio?, icon?, color?, children?} or {separator: true}]}]`; `slider` draws one under the label for a listener with `sliders: true` in its options, and `pressed` gets its new `value`; `checked` draws a checkbox, or a radio button with `radio: true` for a listener with `radios: true` in its options; `icon` is a Mana icon name like `ReactionPlus`, SVG source or an `https` picture; `color` is 0xRRGGBB for the label and icon; `after` places the row below Discord's row of that id (its own, or web's `mute-channel`, `unmute-channel`, `edit-category` and `roles`, which the client gives none), `before` right above one, `group` (ids) last in the group holding one of them, both also by the names `action.place` takes, `lead` (ids, by those names too) first in such a group, or named `above-last` last in the group above the menu's last, `alone` in a new group there, shared by the plugin's such rows, when none is there; `hide` (ids) takes Discord's own rows out of a `message` menu, on x86-64 so far; a listener with `modifiers: true` in its options is asked again as Shift, Ctrl or Alt changes over the open menu; rows with a lower `order` (0) go first. Targets past the four of `menu-target`, of which `targets` answers the ones this build has: `folder` (context `{folder_id, guild_ids}`), `role` (`{role_id, guild_id?}`), `channel-mention` (`{channel_id}`), `stream` (`{user_id, channel_id, guild_id?}`), `textarea` and `channel-attach` (`{channel_id?}`), and more.
      /// Every row and child also takes `disabled: true`, which greys it out and has a press do
      /// nothing while its own submenu still opens, and `icon: {emoji}` for the picture of an
      /// emoji. On `status` (`{user_id}`), the menu where you set your status, `replace: "idle"`,
      /// `"dnd"` or `"invisible"` has Discord's own row of that status list `children` in its
      /// submenu and keeps the rest of it, its press too; a menu without that row gets this one.
      ///
      /// With `emoji` in the options, the `context` on `message` and `textarea` has an `emoji`: what
      /// the right button was on, as `{id}` or `{text}` and maybe `name`, `{}` for one Discord does
      /// not say more of, or `null`. Hosts that can't tell leave it out.
      ///
      /// Three more targets, in x86-64 Discord so far, whose rows go last: `settings-role`
      /// (`{role_id}`), the menu on a role in the server's settings, `expression-picker`
      /// (`{emoji: {id, name, animated} or {text}}`), the one on an emoji in the emoji picker, which
      /// closes before a press comes, and `registered-game` (`{id?, name?, exe_path?}`), the More
      /// menu of a game on the Registered Games page. `children` go flat in these.
      Rows = "rows",
      /// Event: payload `{target, id, child?, path?, context}`; `path` lists the submenu rows down to `child` when it is in a submenu's submenu.
      Pressed = "pressed",
      /// Filter: payload `{url}` for a web link Discord is about to open, answer `{url}` with an app link to open instead, or `{resolve: true}` for a shortlink the host follows redirects of and asks about again (options: `null`).
      OpenLink = "open-link",
      /// Filter: payload `{url}` for a press on the Download button over a message's media, answer `{taken: true}` to keep Discord from downloading it (options: `null`). Windows so far.
      Download = "download",
      /// Event: payload `{id, button: "left"|"middle"|"right"}` for a press on the plugin's own server list button, `{id, row}` for one on its menu (options: `null`).
      ServerButton = "server-button",
      /// Event: payload `{what, id?, button?, to?, folder?, width?, row?}` for what happened on the plugin's own tab bar (options: `null`).
      TabBar = "tab-bar",
   }
}

names! {
   /// `backdrop` operations for `surfaces::call`.
   BackdropOp {
      /// Args `{}`, answers `{wallpaper: string|null, material}`.
      State = "state",
      /// Args `{source: url|path, opacity?, blur?}`, answers `null`.
      SetWallpaper = "set-wallpaper",
      /// Args `{}`, answers `null`.
      ClearWallpaper = "clear-wallpaper",
      /// Args `{material: "none"|"mica"|"acrylic"}`, answers `null`.
      SetMaterial = "set-material",
   }
}

names! {
   /// `backdrop` event kinds for `surfaces::listen`.
   BackdropKind {
      /// Event: payload `{theme: string|null}`.
      ThemeChanged = "theme-changed",
   }
}

names! {
   /// `presence` operations for `surfaces::call`.
   PresenceOp {
      /// Args `{activity: object|null}`, answers `null`.
      SetActivity = "set-activity",
      /// Args `{status?, since?, afk?}`, answers `null`.
      SendPresence = "send-presence",
      /// Args `{properties: object|null}`, answers `null`.
      SetIdentifyProperties = "set-identify-properties",
      /// Args `{properties: object|null, replace?: bool}`, answers `null`.
      /// Changes the `X-Super-Properties` of requests that go out as an
      /// account: a `null` value takes a property out, and with `replace`
      /// nothing of Discord's own stays. It lasts while the plugin holds an
      /// `identify` listener, and a minute without one.
      SetSuperProperties = "set-super-properties",
      /// Args `{}`, answers whether an identify left since Discord started, as
      /// a bool.
      Identified = "identified",
      /// Args `{}`, answers `null`. Sends the voice state update Discord sent last again, through
      /// the `gateway-send` hooks, for each account in a call from this client. Outside a call it
      /// does nothing. Needs the `gateway-send` grant.
      SetVoiceState = "set-voice-state",
      /// Args `{guild?, guilds?: [id], user_ids?: [id], query?, limit?, presences?}`, answers
      /// `{nonce}`. Asks for up to 100 members by id, or for those a name starts with, in one frame
      /// on Discord's own connection and within the limits it keeps itself. Each server answers
      /// with `members-chunk` events of that nonce, after the client took the members in itself.
      RequestMembers = "request-members",
      /// Args `{}`, answers `null`. Lets Discord see the user again after `idle-return`.
      ExitIdle = "exit-idle",
      /// Args `{}`, answers whether it will, as a bool. Has the account in front drop its session
      /// and connect as a new one, so the next `identify` leaves at once. That ends the call it is
      /// in, so ask the user first while in one, and only call it for something they picked.
      Reconnect = "reconnect",
   }
}

names! {
   /// `presence` event kinds for `surfaces::listen`.
   PresenceKind {
      /// Filter: payload `{properties}`, answer `{properties}`. The gateway's
      /// next identify, never the token beside it.
      Identify = "identify",
      /// Filter: payload `{d}`, answer `{d}`.
      VoiceState = "voice-state",
      /// Filter: payload `{status, automatic: bool}`, answer `{status: string|null}`.
      HangStatus = "hang-status",
      /// Event: payload `{guild, nonce, members: [object]}` for a plugin's own requests (options:
      /// `null`).
      MembersChunk = "members-chunk",
      /// Event: payload `{}`. The user is back at the computer after Discord went idle on its own.
      /// While a plugin listens, Discord stays idle until `exit-idle`. Windows.
      IdleReturn = "idle-return",
   }
}

names! {
   /// `plugin-store` operations for `surfaces::call`.
   PluginStoreOp {
      /// Args `{}`, answers `[{name, enabled, kind: "wasm"|"js"|"equicord", restart}]`, `restart`
      /// for one that only starts or stops with Discord.
      List = "list",
      /// Args `{plugin}`, answers `object`.
      GetSettings = "get-settings",
      /// Args `{plugin, settings: object}`, answers `null`.
      SetSettings = "set-settings",
      /// Args `{plugin, enabled: bool}`, answers `null`.
      SetEnabled = "set-enabled",
      /// Args `{}`, answers `[{name, plugins}]`.
      Presets = "presets",
      /// Args `{name}`, answers `null`.
      SavePreset = "save-preset",
      /// Args `{name}`, answers `null`.
      ApplyPreset = "apply-preset",
      /// Args `{}`, answers `{json}`.
      ExportSettings = "export-settings",
      /// Args `{json}`, answers `null`.
      ImportSettings = "import-settings",
      /// Args `{url}`, answers `{plugin}`.
      InstallUrl = "install-url",
      /// Args `{plugin}`, answers `null`.
      OpenSettings = "open-settings",
      /// Args `{}`, answers `null`: opens the folder plugins are installed in.
      OpenFolder = "open-folder",
      /// Args `{}`, answers `[name]`.
      NewPlugins = "new-plugins",
      /// Args `{}`, answers `[{name, enabled, online}]`, `online` for one added by link.
      Themes = "themes",
      /// Args `{name, enabled: bool}`, answers `null`.
      SetTheme = "set-theme",
      /// Args `{plugin}`, answers `[{key, title, kind, value, restart, options?}]`, `kind` one of
      /// `switch`, `select`, `multi`, `slider` (with `min`, `max` and `step`), `button` or `other`.
      /// `restart` marks one that only counts from the next start on.
      Options = "options",
      /// Args `{plugin, key}`: presses a button setting of a plugin that is on. Answers `null`.
      /// `slot` in place of `key`, like `header-actions`, presses the button the plugin has there.
      Press = "press",
      /// Answers `{css, enabled}`.
      QuickCss = "quick-css",
      /// Args `{css?, enabled?: bool}`, answers `null`.
      SetQuickCss = "set-quick-css",
      /// Args `{}`, answers `[{id, at, title, body, icon}]`, the notifications shown, newest first.
      NoticeLog = "notice-log",
      /// Args `{id?}`, answers `null`: forgets that one, or all of them.
      ClearNoticeLog = "clear-notice-log",
      /// Args `{key, value}`, answers `null`: lets every plugin read `value` under `key` in this
      /// plugin's name, also after a restart and while this one is off. `null` takes it back.
      /// Needs no `plugins` grant.
      Share = "share",
      /// Args `{plugin, key}`, answers `{enabled, value}`: what `plugin` shares under `key`, `null`
      /// for nothing, and whether it is on. Needs no `plugins` grant.
      Shared = "shared",
      /// Args `{items: [{id, label, kind?: "button"|"check"|"radio", checked?, children?: [item]}]}`,
      /// answers `null`: the rows this plugin adds to the toolbox while it is on, in place of those
      /// it had. One with `children` opens a submenu. A pressed row comes as
      /// `PluginStoreKind::ToolboxPress`. Needs no `plugins` grant.
      SetToolbox = "set-toolbox",
      /// Args `{}`, answers `[{plugin, title, items}]`, the rows plugins that are on added.
      Toolbox = "toolbox",
      /// Args `{plugin, id}`, answers `null`: presses that row.
      PressToolbox = "press-toolbox",
   }
}

names! {
   /// `plugin-store` event kinds for `surfaces::listen`.
   PluginStoreKind {
      /// Event: payload `{plugin, enabled}`.
      PluginToggled = "plugin-toggled",
      /// Event: payload `{}`.
      PluginsChanged = "plugins-changed",
      /// Event: payload `{plugin, key, value}`, after a plugin changed what it shares. Needs no
      /// `plugins` grant.
      SharedChanged = "shared-changed",
      /// Event: payload `{id}`, after a row this plugin added to the toolbox was pressed. Needs no
      /// `plugins` grant.
      ToolboxPress = "toolbox-press",
   }
}

names! {
   /// `audio` operations for `surfaces::call`. Sounds play over each other, and a plugin's stop when
   /// it is turned off.
   AudioOp {
      /// Args `{sound?: name, file?: path, url?, volume?: 0-100}`, answers `{id}`.
      Play = "play",
      /// Args `{id}`, answers `null`.
      Stop = "stop",
      /// Args `{id}`, answers `null`.
      Pause = "pause",
      /// Args `{id}`, answers `null`.
      Resume = "resume",
      /// Args `{id, volume?, loop?, speed?}`, answers `null`.
      Set = "set",
      /// Args `{id, ms}`, answers `null`.
      Seek = "seek",
      /// Args `{id}`, answers `{position_ms, duration_ms, paused, ended}`.
      Status = "status",
      /// Args `{}`, answers `[name]`.
      Sounds = "sounds",
      /// Args `{sounds: [name], ms}`, answers `null`: the next play of one of Discord's own
      /// sounds that comes within `ms`, 10000 at most, is silent. Each call leaves out one play,
      /// and one without `sounds` takes back those still waited for.
      SkipNext = "skip-next",
      /// Args `{}`, answers `[{id, name, kind: "input"|"output"}]`. Like recording, Windows only.
      Devices = "devices",
      /// Args `{device?, format?: "ogg"|"wav", noise_suppression?: bool, echo_cancellation?: bool}`,
      /// answers `{id}`. The last two are the microphone driver's own processing, on Windows,
      /// where it has any.
      RecordStart = "record-start",
      /// Args `{id, data?: bool}`, answers `{path, format, duration_ms, waveform: [u8], data?: base64}`.
      RecordStop = "record-stop",
   }
}

names! {
   /// `audio` event kinds for `surfaces::listen`.
   AudioKind {
      /// Event: payload `{id}`.
      PlaybackEnded = "playback-ended",
      /// Event: payload `{id, error}`.
      PlaybackError = "playback-error",
      /// Event: payload `{id, level: 0-1}`.
      RecordLevel = "record-level",
   }
}

names! {
   /// `reactions` operations for `surfaces::call`.
   ReactionsOp {
      /// Args `{message, reactions: [{key, users: [{id, avatar}]}], clickable?: bool}`, answers
      /// `null`: draws who reacted after the count of each reaction, whose `key` is the one its
      /// `drawn` event had. `avatar` is a picture's address. A press on an avatar opens the
      /// profile with `clickable`, and reacts without.
      Set = "set",
      /// Args `{message?}`, answers `null`: takes the avatars off one message or all, and sends
      /// `drawn` again for the reactions on screen.
      Forget = "forget",
   }
}

names! {
   /// `reactions` event kinds for `surfaces::listen`.
   ReactionsKind {
      /// Event: payload `{message, key}`, once for each reaction Discord draws. `key` is the
      /// custom emoji's id or the emoji, then `-n` for a normal reaction or another letter for a
      /// super one.
      Drawn = "drawn",
   }
}

names! {
   /// `message-body` operations for `surfaces::call`.
   MessageBodyOp {
      /// Args `{message, blocks: [{text} | {table: {header, align, rows, raw}}], toggle?: bool}`,
      /// answers `null`: draws `blocks` in place of the message's text. A `text` is markdown. A
      /// table's `align` has `"left"`, `"center"`, `"right"` or `null` for each column, `raw` is
      /// how it was written, which `toggle` adds buttons to switch to.
      Set = "set",
      /// Args `{message?}`, answers `null`: gives one message or all their text back, and sends
      /// `drawn` again for the messages on screen.
      Forget = "forget",
      /// Args `{ids: [id]}`, answers `null`: these are all the messages the plugin keeps in the
      /// chat after they were deleted. Their JSON has `"deleted":true` for every plugin that
      /// hears of a click on them, their menu or their buttons. Needs a `deleted` listener first;
      /// goes when that stops.
      MarkDeleted = "mark-deleted",
   }
}

names! {
   /// `message-body` event kinds for `surfaces::listen`.
   MessageBodyKind {
      /// Event: payload `{message, content}`, once for each text a message on screen gets.
      Drawn = "drawn",
      /// Never sent: holds what `mark-deleted` says.
      Deleted = "deleted",
   }
}

names! {
   /// `games` operations for `surfaces::call`.
   GamesOp {
      /// Args `{}`, answers `[{id, name, exe_path}]`: the games Discord's own game detection ever
      /// found or that were added by hand, as its Registered Games lists them. `id` is the
      /// application's, `null` for one Discord doesn't know. Desktop.
      Seen = "seen",
   }
}

names! {
   /// `games` event kinds for `surfaces::listen`.
   GamesKind {
      /// Event: payload `{running}`, how many running games Discord's own game detection has, each
      /// time that number changes.
      Changed = "changed",
   }
}

names! {
   /// `window` operations for `surfaces::call`.
   WindowOp {
      /// Args `{}`, answers `null`: the message Discord jumps to within the next 5 seconds, as
      /// after `ui.open-url` with its link, shows without the flash. Desktop, so far on x86-64.
      NoFlash = "no-flash",
      /// Args `{}`, answers the text selected in the open chat, or `null` without any. A press on
      /// a plugin's menu row still gets what was selected before it. Only where
      /// Discord isn't waiting for the plugin, so not in `double-tapped`, `render` and the like.
      /// Desktop, so far on x86-64.
      SelectedText = "selected-text",
      /// Args `{message}`, answers `null`: opens Discord's window that makes a thread of `message`,
      /// as Create Thread in its menu does. It runs on the next input like `ui.start-gesture`, and
      /// is refused for a message Discord hasn't drawn. Desktop, so far on x86-64.
      CreateThread = "create-thread",
      /// Args `{message}`, answers `{top, bottom, height}`: the edges of what shows of the text of
      /// `message` and the height of the window, in its points, or `null` with none of the text
      /// painted. It takes a frame or two, and until then answers `{waiting: true}`: ask again
      /// after a short `sleep`. x86-64 desktops and macOS.
      MessageBounds = "message-bounds",
      /// Args `{}`, answers Discord's own theme now, `dark`, `light`, `darker` for Ash or
      /// `midnight` for Onyx, or `null` before it is known. Desktop only.
      Theme = "theme",
      /// Args `{theme}`, one of the names `theme` answers, answers `null`: sets the account's
      /// theme through Discord's own user settings update, as picking it on the Appearance page
      /// does. Needs `discord-write`. Desktop only.
      SetTheme = "set-theme",
      /// Args `{}`, answers how wide a tree mounted as `user-panel` is, in pixels at 100% zoom, or
      /// `null` before the pointer was over one. Desktop, so far on x86-64.
      UserPanelWidth = "user-panel-width",
      /// Args `{}`, answers `null`: the panels of `ui.add-user-panel` that are updated from then on
      /// draw under the row with the game or stream you share, in the same card, in place of a
      /// card of their own. Without that row they don't draw. Desktop only.
      PanelsUnderActivity = "panels-under-activity",
      /// Args `{}`, answers whether Reduced Motion is on, in Discord or, while it follows that, on
      /// the computer: what `node.set-motion` keeps still for. Desktop only.
      ReducedMotion = "reduced-motion",
   }
}

names! {
   /// `window` event kinds for `surfaces::listen`.
   WindowKind {
      /// Event: payload `{x, y}`, in the window's pixels. A left click anywhere in one of
      /// Discord's windows, on the release, each click of a fast run on its own. Discord gets
      /// the click as always. Desktop, so far on x86-64 Windows and Linux.
      Click = "click",
      /// Event: payload `{channel, guild}`, ids as text or `null`, when another channel or a page
      /// without one opens in the main window, as `ui.current-place` then tells it. Desktop.
      ChannelChanged = "channel-changed",
      /// Takes channels out of the list of direct messages, its categories and what Alt with Up
      /// and Down goes through (options: `{hidden?: [id], show?: bool, button?: {label, icon}}`).
      /// The open one always stays, and `show` keeps all of them there. `button` puts a Mana icon
      /// with a tooltip left of the + in the list's heading while one of `hidden` is in the
      /// list, and a press on it is the event, with payload `{}`. Of a plugin's listeners the
      /// newest counts, so a change is a new one and then dropping the old. Desktop.
      DmList = "dm-list",
   }
}

names! {
   /// `settings-pages` operations for `surfaces::call`.
   SettingsPagesOp {
      /// Args `{id, title, section?, icon?, last?}`, answers `null`. `icon` is the row's Mana icon
      /// by its name in the running build, like `User`: the puzzle piece without one. `last` puts
      /// the row below the pages of other plugins.
      AddPage = "add-page",
      /// Args `{id}`, answers `null`.
      RemovePage = "remove-page",
      /// Args `{id, label, icon, active?}`, answers `null`: a Mana icon by name beside the
      /// settings' close button, in the brand color while `active`. The same `id` again changes it.
      AddHeaderButton = "add-header-button",
      /// Args `{id}`, answers `null`.
      RemoveHeaderButton = "remove-header-button",
      /// Args `{fields: {<key>: {search?, placeholder?, warning?, presets?, off_while?,
      /// restart?, stick?, hidden?}}}`, answers `null`: looks for fields of the plugin's own settings page, in
      /// place of those given before. `search` puts a text box over a select's options and
      /// `placeholder` shows while none is picked or a text box is empty, `stick` has a slider
      /// under a `marks:` notice only stop on its marks, `warning` draws a notice in yellow, `presets`
      /// are `#rrggbb` colors a color field offers, and `off_while: {key, is}` greys the field
      /// out while setting `key` is on `is`, or on one of the values of a list `is`. Buttons in one row grey out together, when all of
      /// them are off or the row's own notice is. `restart` marks a setting that only counts from the
      /// next start on. `hidden` leaves a field out, for one the plugin draws itself; a host that
      /// doesn't know it shows the field.
      StyleFields = "style-fields",
      /// Args `{page?, tab?, own?, discord?}`, answers `null`. `tab` is one of
      /// Cindercord's own tabs (`"themes"`, `"plugins"`, ...), and `own: true`
      /// opens the calling plugin's settings. `discord` is one of Discord's own
      /// pages by its web route, like `"voice_and_video"`: `not-found-in-this-build`
      /// where the running build has no such page.
      Open = "open",
      /// Args `{}`, answers the routes `open {discord}` takes on this build, `[]` where it
      /// finds none.
      DiscordPages = "discord-pages",
   }
}

names! {
   /// `settings-pages` event kinds for `surfaces::listen`.
   SettingsPagesKind {
      /// Event: payload `{id}`.
      PageOpened = "page-opened",
      /// Event: payload `{id}`.
      HeaderButtonPressed = "header-button-pressed",
      /// Event: payload `{channel, guild?}`.
      ChannelSettingsOpened = "channel-settings-opened",
      /// Filter: payload `{channel, name}`, answer `{name}`.
      ChannelName = "channel-name",
      /// Event: payload `{}`, when the plugin's own settings page opens. Desktop only.
      OwnOpened = "own-opened",
      /// Event: payload `{}`, when that page closes or another plugin's takes its place. Desktop
      /// only.
      OwnClosed = "own-closed",
   }
}

names! {
   /// `notices` operations for `surfaces::call`. What a plugin shows goes when it stops.
   NoticesOp {
      /// Args `{text, kind?: "message"|"success"|"critical", duration?}`, answers `null`: Discord's
      /// own toast, or a banner in its colors where this build has none to call. With a `duration`
      /// in milliseconds a box of ours at the bottom of the window, gone after it, which the
      /// plugin's next one replaces.
      Toast = "toast",
      /// Args `{title, body?, sticky?, picture?, round?}`, answers `{id}`: `ui.notify`, sending
      /// `pressed` when its text is clicked, which closes it.
      Notify = "notify",
      /// Args `{text, button?, action?, kind?: "default"|"warning"|"danger"|"info"|"success"}`,
      /// answers `{id}`: the bar at the top of the window, one at a time in the order shown. Its
      /// button says Dismiss without `button`, and closes the bar unless `action` is true, when it
      /// sends `pressed` and the plugin closes it.
      ShowBar = "show-bar",
      /// Args `{id}`, answers `null`: closes a notification or bar.
      Close = "close",
   }
}

names! {
   /// `notices` event kinds for `surfaces::listen`.
   NoticesKind {
      /// Event: payload `{id}`.
      Pressed = "pressed",
      /// Event: payload `{id}`. The user closed a bar.
      Closed = "closed",
   }
}

names! {
   /// How [`NoticesOp::Toast`] looks.
   ToastKind {
      Message = "message",
      Success = "success",
      Critical = "critical",
   }
}

/// The arguments of [`NoticesOp::Toast`].
#[must_use]
pub fn toast_args(text: &str, kind: ToastKind) -> String {
   format!("{{\"text\":{},\"kind\":\"{}\"}}", json_text(text), kind.name())
}

/// [`toast_args`] for a toast that goes after `ms`.
#[must_use]
pub fn brief_toast_args(text: &str, kind: ToastKind, ms: u32) -> String {
   format!(
      "{{\"text\":{},\"kind\":\"{}\",\"duration\":{ms}}}",
      json_text(text),
      kind.name()
   )
}

/// `text` as a JSON string.
#[must_use]
pub fn json_text(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for letter in text.chars() {
      match letter {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         letter if letter.is_control() => {
            // Control characters end at U+009F.
            const DIGITS: &[u8; 16] = b"0123456789abcdef";
            let code = letter as usize;
            out.push_str("\\u00");
            out.push(char::from(DIGITS[code >> 4 & 0xF]));
            out.push(char::from(DIGITS[code & 0xF]));
         },
         letter => out.push(letter),
      }
   }
   out.push('"');
   out
}

names! {
   /// API endpoints the host matches by name, for `discord.endpoint.named`.
   Api {
      /// `/channels/{channel}/messages`
      Messages = "messages",
      /// `/channels/{channel}/messages/{message}`
      Message = "message",
      /// `/channels/{channel}/messages/search` and `/guilds/{guild}/messages/search`, read with
      /// `GET`, and the `POST` `search/tabs` under those and `/users/@me/messages`.
      Search = "search",
      /// `/channels/{channel}/pins` and `/channels/{channel}/messages/pins`
      Pins = "pins",
      /// `/channels/{channel}/attachments`
      Attachments = "attachments",
      /// `/channels/{channel}/typing`
      Typing = "typing",
      /// `/users/{user}/profile`
      Profile = "profile",
      /// `/users/{user}/badges`
      Badges = "badges",
      /// `/users/@me/relationships`
      Relationships = "relationships",
      /// `/channels/{channel}/messages/{message}/reactions/{emoji}/@me`
      Reaction = "reaction",
   }
}

names! {
   /// Discord's own rows in its context menus, which `ui.action.place` puts a row next to.
   MenuRow {
      /// Whichever row the message menu, or on phones a channel's, starts with. Phones take a row
      /// only `before` it.
      First = "first",
      /// Mark As Read, on people, channels and group DMs.
      MarkRead = "mark-read",
      /// Mute or Unmute, on a channel, category, group DM or server.
      Mute = "mute",
      /// A server's Privacy Settings.
      Privacy = "privacy",
      /// A server member's Roles.
      Roles = "roles",
      CloseDm = "close-dm",
      LeaveGroup = "leave-group",
      /// A message's Reply.
      Reply = "reply",
      /// A message's Forward.
      Forward = "forward",
      /// A message's Copy Text.
      CopyText = "copy-text",
      /// A message's Copy Message Link.
      CopyLink = "copy-link",
      /// A message's Delete Message.
      Delete = "delete",
   }
}

names! {
   /// Places `ui.mount` puts a node, by name.
   Slot {
      ComposerActions = "composer-actions",
      /// The account row at the foot of the channel list, ahead of Mute, on Desktop.
      AccountActions = "account-actions",
      HeaderActions = "header-actions",
      ServerList = "server-list",
      GifPicker = "gif-picker",
      /// The plugin's own settings page, below its settings. `settings-page:<key>` goes in place
      /// of the notice with that key.
      SettingsPage = "settings-page",
   }
}

names! {
   /// Places `ui.decorate` draws, by name.
   Decoration {
      /// One line per piece under a message, with icons alongside text. The id is the message's.
      MessageContent = "message-content",
      /// A line under a message's content, its text taken as Discord markup (mentions,
      /// emojis, timestamps and markdown) in the message's server and channel. Desktop draws it
      /// like a message, and phones as plain text with names. Hosts from before it refuse it as
      /// `not-found-in-this-build`.
      MessageContentMarkup = "message-content-markup",
      /// After the timestamp on phones. Desktop draws it after the author or below a
      /// headerless message.
      MessageHeader = "message-header",
      /// A mark on a message, identified by its message id.
      ///
      /// Desktop shows it after the author's name. Without a header, the first icon appears
      /// beside the timestamp on hover. Text and marks on clients without hover support go
      /// below the message. Phones show marks after the timestamp or beside the text.
      MessageMark = "message-mark",
      /// The tooltip of the icon on a timed out author, on Desktop. The id is the message's, and
      /// the pieces' text replaces Discord's. Hosts from before it refuse it as
      /// `not-found-in-this-build`.
      TimeoutTooltip = "timeout-tooltip",
      /// A message's body text, on Desktop. The id is the message's. Pieces are not drawn: the
      /// tint mixes into the text's own color with its alpha as the share, and the author's name
      /// keeps its color. Up to two color-only pieces supply further gradient stops, each
      /// mixed by its own alpha.
      MessageText = "message-text",
      /// After a name in the member and DM lists, and after the display name on phone
      /// profiles. The id is the user's.
      MemberName = "member-name",
      /// After the author's name in message headers. The id is the user's.
      AuthorName = "author-name",
      /// Before a channel's name in the channel list, on Desktop. The id is the channel's.
      ChannelStart = "channel-start",
      /// At the channel row's end, on Desktop.
      ChannelEnd = "channel-end",
      /// At the end of someone's row under a voice channel, ahead of Discord's own icons, on
      /// Desktop x86-64 like the two after it. The id is the user's. Hosts from before these
      /// refuse them as `not-found-in-this-build`.
      VoiceUser = "voice-user",
      /// At the top of the card that opens over someone in voice. The id is the user's. Discord
      /// opens it only for people with a stream or an activity to show, and some builds have no
      /// such card and refuse this.
      VoiceCard = "voice-card",
      /// Round buttons after Join in the window of an incoming call, one for each piece. The id is
      /// the channel's, and `decorator.set-pressable` makes them pressable. Some builds have no
      /// place for them and refuse this.
      IncomingCall = "incoming-call",
      /// A row at the bottom of a server's tooltip, on Desktop. The id is the server's.
      ServerTooltip = "server-tooltip",
      /// Above a message's content, on Desktop. The id is the message's, and each piece's text is
      /// an earlier version, oldest first, drawn dimmed in the message's type with Discord's
      /// "(edited)" after it. Hosts from before it refuse it as `not-found-in-this-build`.
      MessageEdits = "message-edits",
      /// A message's row, on Desktop. The id is the message's. Pieces are not drawn: the tint
      /// washes the row's background, its alpha the strength. Hosts from before it refuse it as
      /// `not-found-in-this-build`.
      MessageRow = "message-row",
      /// The toolbar over a hovered message, on Desktop. The id is the message's. Pieces are not
      /// drawn: answering at all hides Discord's own buttons there, like for a message that is
      /// gone, and leaves those of `ui.add_message_button`. Hosts from before it refuse it as
      /// `not-found-in-this-build`.
      MessageToolbar = "message-toolbar",
      /// A message's pictures, videos, stickers and emoji, on Desktop. The id is the message's.
      /// Pieces are not drawn: answering at all draws them in gray, each in color while the
      /// pointer is on it. Hosts from before it refuse it as `not-found-in-this-build`.
      MessageMedia = "message-media",
      /// The character count under the message box, on Desktop x86-64. The id is
      /// `limit << 32 | length`, in characters. While a plugin decorates it, the count shows
      /// for any text within the limit, and the first piece's text (up to 19 bytes) stands in
      /// for the characters left. Over the limit Discord's own count stays. Hosts from before it
      /// refuse it as `not-found-in-this-build`.
      ComposerCount = "composer-count",
      /// Over the member list, on Desktop. The id is the open channel's. The pieces go side by
      /// side in the middle, each with its tooltip. Hosts from before it refuse it as
      /// `not-found-in-this-build`.
      MemberListTop = "member-list-top",
      /// Draw avatars and text after reaction counts on x86-64 Windows and Linux.
      ///
      /// The id identifies the message. Each piece matches a reaction by index and draws the
      /// icons' URIs as round pictures before its text. Duplicate emoji names are skipped.
      MessageReactions = "message-reactions",
   }
}

names! {
   /// Switches in the account's settings by their dotted keys, for
   /// `discord-write.set-account-switch`.
   ///
   /// These are the 48 that Discord 2.0.101321 writes as switches. Any other switch key the
   /// running build has works too.
   AccountSwitch {
      AlwaysDeliver = "ads.always_deliver",
      DarkSidebar = "appearance.dark_sidebar",
      DeveloperMode = "appearance.developer_mode",
      AllowVoiceRecording = "clips.allow_voice_recording",
      RtcPanelShowVoiceStates = "debug.rtc_panel_show_voice_states",
      ViewedTutorial = "inbox.viewed_tutorial",
      CustomStatusPushNotifications = "notifications.custom_status_push_notifications",
      EnableBurstReactionNotifications = "notifications.enable_burst_reaction_notifications",
      EnableFriendAnniversaryNotifications = "notifications.enable_friend_anniversary_notifications",
      EnableFriendGamingActivityNotifications = "notifications.enable_friend_gaming_activity_notifications",
      EnableFriendOnlineNotifications = "notifications.enable_friend_online_notifications",
      EnableProfileUpdatesNotifications = "notifications.enable_profile_updates_notifications",
      EnableScreenDowntimeScheduleNotifications = "notifications.enable_screen_downtime_schedule_notifications",
      EnableSummaryReminderNotifications = "notifications.enable_summary_reminder_notifications",
      EnableUpcomingServerEventNotifications = "notifications.enable_upcoming_server_event_notifications",
      EnableVoiceActivityNotifications = "notifications.enable_voice_activity_notifications",
      NotifyFriendsOnComeOnline = "notifications.notify_friends_on_come_online",
      NotifyFriendsOnCustomStatusUpdate = "notifications.notify_friends_on_custom_status_update",
      NotifyFriendsOnGoLive = "notifications.notify_friends_on_go_live",
      NotifyFriendsOnProfileUpdate = "notifications.notify_friends_on_profile_update",
      NotifyServerMembersOnGoLive = "notifications.notify_server_members_on_go_live",
      AllowActivityPartyPrivacyFriends = "privacy.allow_activity_party_privacy_friends",
      AllowActivityPartyPrivacyVoiceChannel = "privacy.allow_activity_party_privacy_voice_channel",
      DetectPlatformAccounts = "privacy.detect_platform_accounts",
      FamilyCenterEnabledV2 = "privacy.family_center_enabled_v2",
      ShowCurrentGame = "status.show_current_game",
      AnimateEmoji = "text_and_images.animate_emoji",
      ConvertEmoticons = "text_and_images.convert_emoticons",
      DisplayCompactAvatars = "text_and_images.display_compact_avatars",
      EnableTtsCommand = "text_and_images.enable_tts_command",
      GifAutoPlay = "text_and_images.gif_auto_play",
      IncludeGameMentionsInAutocomplete = "text_and_images.include_game_mentions_in_autocomplete",
      IncludeStickersInAutocomplete = "text_and_images.include_stickers_in_autocomplete",
      InlineAttachmentMedia = "text_and_images.inline_attachment_media",
      InlineEmbedMedia = "text_and_images.inline_embed_media",
      IsCrossDmSearchEnabled = "text_and_images.is_cross_dm_search_enabled",
      MessageDisplayCompact = "text_and_images.message_display_compact",
      RenderEmbeds = "text_and_images.render_embeds",
      RenderReactions = "text_and_images.render_reactions",
      ShowCommandSuggestions = "text_and_images.show_command_suggestions",
      UseLegacyChatInput = "text_and_images.use_legacy_chat_input",
      UseRichChatInput = "text_and_images.use_rich_chat_input",
      UseThreadSidebar = "text_and_images.use_thread_sidebar",
      ViewImageDescriptions = "text_and_images.view_image_descriptions",
      AlwaysPreviewVideo = "voice_and_video.always_preview_video",
      DisableStreamPreviews = "voice_and_video.disable_stream_previews",
      NativePhoneIntegrationEnabled = "voice_and_video.native_phone_integration_enabled",
      StreamNotificationsEnabled = "voice_and_video.stream_notifications_enabled",
   }
}

/// The query that reads the account's settings out of the cache, for
/// [`UserSettings`].
pub const USER_SETTINGS: &str = "SELECT v FROM user_settings_proto WHERE k = 'settings.preloaded'";

/// The account's `PreloadedUserSettings` protobuf, as the cache keeps it.
/// A field the protobuf leaves out reads as `None`.
pub struct UserSettings<'a>(&'a [u8]);

impl<'a> UserSettings<'a> {
   #[must_use]
   pub const fn new(proto: &'a [u8]) -> Self {
      Self(proto)
   }

   /// The bytes of `settings.proto` in a `USER_SETTINGS_PROTO_UPDATE`, which
   /// is base64, for [`UserSettings::new`]. The settings a partial update
   /// leaves alone are not in it.
   #[must_use]
   pub fn decode(proto: &str) -> Option<Vec<u8>> {
      let mut out = Vec::with_capacity(proto.len() / 4 * 3);
      let (mut bits, mut count) = (0_u32, 0_u32);
      for byte in proto.trim_end_matches('=').bytes() {
         let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
         };
         bits = bits << 6 | u32::from(value);
         count += 6;
         if count >= 8 {
            count -= 8;
            let [.., low] = (bits >> count).to_be_bytes();
            out.push(low);
         }
      }
      Some(out)
   }

   /// `localization.locale`, like `en-US`.
   #[must_use]
   pub fn locale(&self) -> Option<&'a str> {
      let value = message(self.0, 12).and_then(|localization| message(localization, 1))?;
      str::from_utf8(message(value, 1)?).ok()
   }

   /// `status.status`: `online`, `idle`, `dnd` or `invisible`.
   #[must_use]
   pub fn status(&self) -> Option<&'a str> {
      let value = message(self.0, 11).and_then(|status| message(status, 1))?;
      str::from_utf8(message(value, 1)?).ok()
   }

   /// `status.show_current_game`, which Discord takes as on when unset.
   #[must_use]
   pub fn shows_current_game(&self) -> Option<bool> {
      self.wrapped_bool(11, 3)
   }

   fn wrapped_bool(&self, section: u64, key: u64) -> Option<bool> {
      let value = message(message(self.0, section)?, key)?;
      Some(
         fields(value)
            .any(|(number, field)| number == 1 && matches!(field, Field::Varint(on) if on != 0)),
      )
   }

   /// `voice_and_video.disable_stream_previews`, which Discord takes as off
   /// when unset.
   #[must_use]
   pub fn disables_stream_previews(&self) -> bool {
      self.wrapped_bool(5, 10).unwrap_or(false)
   }
}

enum Field<'a> {
   Varint(u64),
   Bytes(&'a [u8]),
   Fixed,
}

/// The last length-delimited field `number` of `proto`, the one a reader
/// keeps.
fn message(proto: &[u8], number: u64) -> Option<&[u8]> {
   fields(proto)
      .filter_map(|(at, field)| {
         match field {
            Field::Bytes(bytes) if at == number => Some(bytes),
            _ => None,
         }
      })
      .last()
}

/// Each field of `proto` in order, stopping at the first that does not
/// decode.
fn fields(mut proto: &[u8]) -> impl Iterator<Item = (u64, Field<'_>)> {
   std::iter::from_fn(move || {
      let key = varint(&mut proto)?;
      let field = match key & 7 {
         0 => Field::Varint(varint(&mut proto)?),
         1 | 5 => {
            let width = if key & 7 == 1 { 8 } else { 4 };
            proto = proto.get(width..)?;
            Field::Fixed
         },
         2 => {
            let len = usize::try_from(varint(&mut proto)?).ok()?;
            let (bytes, rest) = proto.split_at_checked(len)?;
            proto = rest;
            Field::Bytes(bytes)
         },
         _ => return None,
      };
      Some((key >> 3, field))
   })
}

fn varint(proto: &mut &[u8]) -> Option<u64> {
   let mut value = 0u64;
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

#[cfg(test)]
mod tests {
   use super::{
      DecorationPart,
      DecorationParts,
      Detail,
      PieceDetail,
      Pin,
      PinPlace,
      UserSettings,
      pin_ids,
   };

   #[test]
   fn details_leave_out_what_is_unset() {
      assert_eq!(Detail::default().json(), "{}");
      let detail = Detail {
         pieces: &[PieceDetail::default(), PieceDetail {
            tooltip: Some("a \"b\"\n\\"),
            stacked: true,
            ..PieceDetail::default()
         }],
         before: true,
         name_color: Some("#ff0000"),
         ..Detail::default()
      };
      assert_eq!(
         detail.json(),
         r##"{"pieces":[{},{"tooltip":"a \"b\"\u000a\\","stacked":true}],"before":true,"nameColor":"#ff0000"}"##
      );
   }

   #[test]
   fn parts_are_whole_names() {
      let parts = DecorationParts::new(r#"["name-color","tooltip"]"#.to_owned());
      assert!(parts.has(DecorationPart::NameColor) && parts.has(DecorationPart::Tooltip));
      assert!(!parts.has(DecorationPart::Name));
      assert!(!DecorationParts::default().has(DecorationPart::Name));
   }

   #[test]
   fn pins_are_written_and_their_presses_read() {
      let pin = Pin {
         on: "quest-tile",
         ids: &[7, 8],
         place: PinPlace::Over,
         inset: [Some(6.0), None, None, Some(4.5)],
         press: true,
         ..Pin::default()
      };
      assert_eq!(
         pin.json(),
         r#"{"on":"quest-tile","ids":["7","8"],"place":"over","inset":{"top":6,"left":4.5},"padding":[0,0],"radius":0,"icon":[],"press":true}"#
      );
      assert_eq!(pin_ids(r#"{"ids":["7","123"],"names":["quest-tile"]}"#), [7, 123]);
      assert_eq!(pin_ids("null"), [0; 0]);
   }

   #[test]
   fn reads_the_status_out_of_a_settings_update() {
      // `status { status { value: "dnd" } show_current_game { value: true } }`.
      let proto = UserSettings::decode("WgsKBQoDZG5kGgIIAQ==").unwrap();
      let settings = UserSettings::new(&proto);
      assert_eq!(settings.status(), Some("dnd"));
      assert_eq!(settings.shows_current_game(), Some(true));
   }

   #[test]
   fn a_settings_update_may_leave_the_status_out() {
      let proto = UserSettings::decode("WgQaAggB").unwrap();
      assert_eq!(UserSettings::new(&proto).status(), None);
      assert_eq!(UserSettings::decode("W~"), None);
   }

   #[test]
   fn a_toast_is_quoted_as_json() {
      assert_eq!(
         super::toast_args("Say \"hi\"\\\n", super::ToastKind::Critical),
         r#"{"text":"Say \"hi\"\\\u000a","kind":"critical"}"#
      );
   }
}
