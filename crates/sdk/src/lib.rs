//! The one dependency a Sunbird wasm plugin needs. `sunbird_sdk::plugin` and
//! the derives expand to paths through this crate, so a plugin's
//! `wit-bindgen` and allocator always match the SDK's.
//!
//! The interface passes gateway events, tweaks, API endpoints, mount slots and
//! decoration places by name, so a new one never changes it and plugins built
//! before it keep loading. [`Event`], [`Tweak`], [`Api`], [`Slot`] and
//! [`Decoration`] type the names this SDK knows, and [`SendOp`] the opcodes.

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
      MessageCreate = "MESSAGE_CREATE",
      MessageUpdate = "MESSAGE_UPDATE",
      MessageDelete = "MESSAGE_DELETE",
      MessageDeleteBulk = "MESSAGE_DELETE_BULK",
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
      /// Profile popouts draw every role in their list, not just the ones that fit.
      ExpandProfileRoles = "expand-profile-roles",
      /// Forwarding to one destination keeps the current channel open.
      StayAfterForward = "stay-after-forward",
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
      /// Go Live offers its Nitro and boost tiers (1080p, 1440p, Source, 60 FPS).
      UnlockStreamQuality = "unlock-stream-quality",
      /// Wheel scrolling in the message and DM lists goes as far per line as in Settings,
      /// following Discord's zoom. Linux only.
      WheelLineHeight = "wheel-line-height",
      /// The compositor draws the window's titlebar and frame, and Discord drops its own window
      /// buttons. Applies to windows opened after it is taken, so from the next start. Linux only.
      NativeTitlebar = "native-titlebar",
      /// New and deleted messages appear and disappear without fading.
      /// x86-64 only.
      NoAnimationMessageFade = "no-animation-message-fade",
      /// In a message box Enter starts a new line and Ctrl+Enter (Command+Enter on macOS)
      /// sends. x86-64 and macOS.
      CtrlEnterSend = "ctrl-enter-send",
      /// A GIF chosen in the picker goes into the message box as its link instead of being
      /// sent. Desktop.
      GifPaste = "gif-paste",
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
      /// The GIF picker's "Search Klipy" line names Tenor, in the user's language. The newest
      /// hold of the two wins. x86-64 desktop.
      GifSearchTenor = "gif-search-tenor",
      /// The GIF picker's "Search Klipy" line names Giphy, in the user's language. x86-64
      /// desktop.
      GifSearchGiphy = "gif-search-giphy",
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
      /// Settings opens without its slide-in animation and delay. Desktop; not found in this
      /// build until its patch lands.
      NoSettingsAnimation = "no-settings-animation",
   }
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

/// The `tweaks.take` name that plays Discord's own sounds (notifications,
/// calls, mutes, not voice or video) at `percent` (0 to 100) of their volume
/// on Desktop. The lowest any plugin holds wins.
#[must_use]
pub fn sound_volume(percent: u8) -> String {
   format!("sound-volume-{percent}")
}

names! {
   /// Wave 2 host surface areas for `surfaces::call` and `surfaces::listen` (grant
   /// `surfaces`). Arguments, answers and payloads are JSON; `presence` and `plugin-store`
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
   }
}

names! {
   /// `composer` operations for `surfaces::call`.
   ComposerOp {
      /// Args `{}`, answers `{channel, text, selection: [start, end], editing: bool, thread: bool}`.
      GetDraft = "get-draft",
      /// Args `{text, selection?: [start, end]}`, answers `null`.
      SetDraft = "set-draft",
      /// Args `{start, end, text}`, answers `null`.
      ReplaceRange = "replace-range",
      /// Args `{text}`, answers `null`.
      Insert = "insert",
      /// Args `{text: string|null, tone?: "normal"|"warning"|"danger"}`, answers `null`.
      SetOverlay = "set-overlay",
      /// Args `{id, keys: string|null}`, answers `null`.
      SetHoldShortcut = "set-hold-shortcut",
      /// Args `{items: [string]|null, selected?, title?}`, answers `null`.
      SetPopup = "set-popup",
      /// Args `{chips: [{text, kind?: "plain"|"primary"|"fix"|"literal"|"undo", hint?}]|null}`,
      /// answers `null`. A row of chips over the box that takes no keys;
      /// presses arrive as `popup` events.
      SetStrip = "set-strip",
   }
}

names! {
   /// `composer` event kinds for `surfaces::listen`.
   ComposerKind {
      /// Event: payload `{channel, text, selection, editing}`.
      DraftChanged = "draft-changed",
      /// Filter: payload `{key, ctrl, shift, alt, meta, text}`, answer `{handled: bool}`.
      Key = "key",
      /// Filter: payload `{channel, text, html?}`, answer `{text} | {cancel: true}`.
      Paste = "paste",
      /// Filter: payload `{prefix, query, items: [{kind, id, name}]}`, answer `{items}`.
      Autocomplete = "autocomplete",
      /// Event, to the owning plugin only: payload `{button, tag, mouse: "right"|"middle", channel}`.
      ButtonContext = "button-context",
      /// Event: payload `{channel}`.
      SendContext = "send-context",
      /// Event: payload `{id, down: bool}`.
      Hold = "hold",
      /// Event: payload `{action: "pick", index, item} | {action: "dismiss"}`,
      /// or `{action: "chip"|"context", index, item}` for a strip chip pressed or
      /// right-clicked.
      Popup = "popup",
   }
}

names! {
   /// `profile` operations for `surfaces::call`.
   ProfileOp {
      /// Args `{user, guild?}`, answers `null`.
      Open = "open",
      /// Args `{user?}`, answers `null`.
      Refresh = "refresh",
   }
}

names! {
   /// `profile` event kinds for `surfaces::listen`.
   ProfileKind {
      /// Filter: payload `{user, guild?}`, answer `[{title, lines: [markup]}]`.
      Sections = "sections",
      /// Filter: payload `{user, guild?}`, answer `[{id, title, lines: [markup]}]`.
      Tabs = "tabs",
      /// Filter: payload `{user, guild?}`, answer
      /// `[{id, label, icon?, place?, swatch?, corner?, tooltip?, surfaces?}]`.
      /// `place` is `"row"` (default, a button under the card), `"banner"` (a
      /// small pill on the banner's `corner`, `"left"` or `"right"`) or
      /// `"actions"` (a square icon button after the full profile's More
      /// button); `swatch` is a 0xRRGGBB colour dot drawn in place of the
      /// icon; `tooltip` shows above a pill or square on hover; `surfaces`
      /// limits a pill or square to the `"popout"`, `"modal"` (full profile)
      /// and/or `"sidebar"` (DM panel) cards, all when absent.
      Buttons = "buttons",
      /// Filter: payload `{user, guild?}`, answer `[{id, label, danger?}]`.
      OverflowRows = "overflow-rows",
      /// Filter: payload `{user, guild?}`, answer `[{icon, tooltip?, color?}]`, `color` as 0xRRGGBB.
      NicknameIcons = "nickname-icons",
      /// Filter: payload `{user, badge, tooltip}`, answer `{tooltip}`.
      BadgeTooltip = "badge-tooltip",
      /// Event: payload `{what: "button"|"overflow"|"badge"|"role"|"avatar"|"banner", id, user, guild?, mouse?}`,
      /// `mouse` `"left"` or `"right"` for buttons.
      Pressed = "pressed",
   }
}

names! {
   /// `menus` operations for `surfaces::call`.
   MenusOp {
      /// Args `{}`, answers `[target]`.
      Targets = "targets",
   }
}

names! {
   /// `menus` event kinds for `surfaces::listen`.
   MenusKind {
      /// Filter: payload `{target, context}  (options: {target})`, answer `[{id, label, danger?, icon?, children?: [{id, label, icon?}]}]`; `icon` is a Mana icon name like `ReactionPlus`, a top-level row without one shows the plugin puzzle piece.
      Rows = "rows",
      /// Event: payload `{target, id, child?, context}`.
      Pressed = "pressed",
      /// Filter: payload `{url}` for a web link Discord is about to open, answer `{url}` with an app link to open instead, or `{resolve: true}` for a shortlink the host follows redirects of and asks about again (options: `null`).
      OpenLink = "open-link",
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
      /// Args `{properties: object|null}`, answers `null`.
      SetSuperProperties = "set-super-properties",
      /// Args `{self_mute?, self_deaf?}`, answers `null`.
      SetVoiceState = "set-voice-state",
      /// Args `{guild, user_ids?: [id], query?, limit?}`, answers `{nonce}`.
      RequestMembers = "request-members",
   }
}

names! {
   /// `presence` event kinds for `surfaces::listen`.
   PresenceKind {
      /// Filter: payload `{properties}`, answer `{properties}`.
      Identify = "identify",
      /// Filter: payload `{d}`, answer `{d}`.
      VoiceState = "voice-state",
      /// Filter: payload `{status, automatic: bool}`, answer `{status: string|null}`.
      HangStatus = "hang-status",
      /// Event: payload `{guild, nonce, members: [object]}`.
      MembersChunk = "members-chunk",
   }
}

names! {
   /// `plugin-store` operations for `surfaces::call`.
   PluginStoreOp {
      /// Args `{}`, answers `[{name, enabled, kind: "wasm"|"js"|"equicord"}]`.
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
      /// Args `{}`, answers `[name]`.
      NewPlugins = "new-plugins",
      /// Args `{}`, answers `[{name, enabled}]`.
      Themes = "themes",
      /// Args `{name, enabled: bool}`, answers `null`.
      SetTheme = "set-theme",
      /// Args `{plugin}`, answers `[{key, title, kind, value, options?}]`, `kind` one of
      /// `switch`, `select`, `multi`, `button` or `other`.
      Options = "options",
      /// Args `{plugin, key}`: presses a button setting of a plugin that is on. Answers `null`.
      Press = "press",
      /// Answers `{css, enabled}`.
      QuickCss = "quick-css",
      /// Args `{css?, enabled?: bool}`, answers `null`.
      SetQuickCss = "set-quick-css",
   }
}

names! {
   /// `plugin-store` event kinds for `surfaces::listen`.
   PluginStoreKind {
      /// Event: payload `{plugin, enabled}`.
      PluginToggled = "plugin-toggled",
      /// Event: payload `{}`.
      PluginsChanged = "plugins-changed",
   }
}

names! {
   /// `audio` operations for `surfaces::call`.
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
      /// Args `{}`, answers `[{id, name, kind: "input"|"output"}]`.
      Devices = "devices",
      /// Args `{device?}`, answers `{id}`.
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
   /// `settings-pages` operations for `surfaces::call`.
   SettingsPagesOp {
      /// Args `{id, title, section?}`, answers `null`.
      AddPage = "add-page",
      /// Args `{id}`, answers `null`.
      RemovePage = "remove-page",
      /// Args `{id, label, icon?}`, answers `null`.
      AddHeaderButton = "add-header-button",
      /// Args `{id}`, answers `null`.
      RemoveHeaderButton = "remove-header-button",
      /// Args `{page?, tab?}`, answers `null`. `tab` is one of Cindercord's
      /// own tabs (`"themes"`, `"plugins"`, ...).
      Open = "open",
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
   }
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
   /// Places `ui.mount` puts a node, by name.
   Slot {
      ComposerActions = "composer-actions",
      /// The account row at the foot of the channel list, ahead of Mute, on Desktop.
      AccountActions = "account-actions",
      HeaderActions = "header-actions",
      ServerList = "server-list",
      GifPicker = "gif-picker",
      SettingsPage = "settings-page",
   }
}

names! {
   /// Places `ui.decorate` draws, by name.
   Decoration {
      /// A line under a message's content. The id is the message's.
      MessageContent = "message-content",
      /// A line under a message's content, its text taken as Discord markup (mentions,
      /// emojis, timestamps and markdown) in the message's server and channel. Desktop draws it
      /// like a message, and phones as plain text with names. Hosts from before it refuse it as
      /// `not-found-in-this-build`.
      MessageContentMarkup = "message-content-markup",
      /// After a message's timestamp, on phones. Desktop draws it under the content.
      MessageHeader = "message-header",
      /// A message's body text, on Desktop. The id is the message's. Pieces are not drawn: the
      /// tint mixes into the text's own color with its alpha as the share, and the author's name
      /// keeps its color.
      MessageText = "message-text",
      /// After a name in the member and DM lists. The id is the user's.
      MemberName = "member-name",
      /// After the author's name in message headers. The id is the user's.
      AuthorName = "author-name",
      /// Before a channel's name in the channel list, on Desktop. The id is the channel's.
      ChannelStart = "channel-start",
      /// At the channel row's end, on Desktop.
      ChannelEnd = "channel-end",
      /// A row at the bottom of a server's tooltip, on Desktop. The id is the server's.
      ServerTooltip = "server-tooltip",
   }
}
