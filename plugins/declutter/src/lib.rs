//! Port of Equicord's Declutter by Leon135, prism, Kyuuhachi and SomeAspy.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/declutter

use std::{
   cell::RefCell,
   fmt::Write as _,
};

use exports::sunbird::plugin::rewrite_handler::Verdict;
use sunbird::plugin::{
   appearance::{
      Look,
      LookError,
      element_rules,
   },
   discord::{
      Interceptor,
      Request,
      Response,
      Route,
   },
   discord_write::intercept_responses,
   entities::Body,
   gateway::{
      Filter,
      Payload,
      Subscription,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   rewrite::intercept,
   tweaks::{
      Held,
      hide,
      take,
   },
};
use sunbird_sdk::{
   Api,
   Event,
   Tweak,
};

/// What brings people's nameplates and server tags.
const EVENTS: [&str; 16] = [
   Event::MessageCreate.name(),
   Event::MessageUpdate.name(),
   Event::Ready.name(),
   "READY_SUPPLEMENTAL",
   "INITIAL_GUILD",
   Event::GuildCreate.name(),
   "GUILD_MEMBER_ADD",
   Event::GuildMemberUpdate.name(),
   "GUILD_MEMBERS_CHUNK",
   "GUILD_MEMBER_LIST_UPDATE",
   "PRESENCE_UPDATE",
   "THREAD_MEMBERS_UPDATE",
   Event::ChannelCreate.name(),
   "RELATIONSHIP_ADD",
   "RELATIONSHIP_UPDATE",
   "USER_UPDATE",
];
const RESPONSES: [Api; 5] = [
   Api::Messages,
   Api::Message,
   Api::Search,
   Api::Pins,
   Api::Relationships,
];

/// The kinds of a profile's `collectibles`.
const EFFECT: u64 = 1;
const FRAME: u64 = 3;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   People,
   Profile,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(key = "heading:userProfile", title = "User Profile")]
   _user_profile_heading: (),
   #[setting(
      key = "removeAvatarDecoration",
      title = "Remove Avatar Decoration",
      description = "Remove avatar decorations.",
      default = false
   )]
   decorations:           bool,
   #[setting(
      key = "removeNameplate",
      title = "Remove Nameplate",
      description = "Remove nameplates.",
      default = true
   )]
   nameplates:            bool,
   #[setting(
      key = "removeProfileEffect",
      title = "Remove Profile Effect",
      description = "Remove profile animation effects on open.",
      default = true
   )]
   effects:               bool,
   #[setting(
      key = "removeProfileFrame",
      title = "Remove Profile Frame",
      description = "Remove profile frames.",
      default = true
   )]
   frames:                bool,
   #[setting(
      key = "removeClanTag",
      title = "Remove Clan Tag",
      description = "Remove clan tags.",
      default = true
   )]
   clan_tags:             bool,
   #[setting(
      key = "removeDisplayNameStyles",
      title = "Remove Display Name Styles",
      description = "Remove animated/styled display names in the member list.",
      default = true,
      tweak = PlainMemberNames
   )]
   _name_styles:          bool,
   #[setting(
      key = "alwaysShowUsername",
      title = "Always Show Username",
      description = "Always show username instead of status.",
      default = true,
      tweak = AlwaysShowUsername
   )]
   _always_username:      bool,
   #[setting(
      key = "accessibilityNotice",
      title = "Accessibility",
      description = "Discord already has a built-in username style option in Accessibility \
                     settings."
   )]
   _accessibility_notice: (),
   #[setting(key = "heading:friendsList", title = "Above Friends/DMs List")]
   _dms_heading:          (),
   #[setting(
      key = "removeShopAboveDms",
      title = "Remove Shop Above Dms",
      description = "Remove shops above DMs list.",
      default = false
   )]
   shop:                  bool,
   #[setting(
      key = "removeQuestsAboveDms",
      title = "Remove Quests Above Dms",
      description = "Remove quests above DMs list.",
      default = false
   )]
   quests:                bool,
   #[setting(
      key = "removeLibraryAboveDms",
      title = "Remove Library Above Dms",
      description = "Remove library above DMs list.",
      default = false
   )]
   library:               bool,
   #[setting(
      key = "removeFamilyCenterAboveDms",
      title = "Remove Family Center Above Dms",
      description = "Remove family center above DMs list.",
      default = false
   )]
   family_center:         bool,
   #[setting(key = "heading:misc", title = "Misc")]
   _misc_heading:         (),
   #[setting(
      key = "removeServerBoostInfo",
      title = "Remove Server Boost Info",
      description = "Remove server boost info above channel list.",
      default = true
   )]
   boosts:                bool,
   #[setting(
      key = "removeBillingSettings",
      title = "Remove Billing Settings",
      description = "Remove billing settings.",
      default = true
   )]
   billing:               bool,
   #[setting(
      key = "removeGiftButton",
      title = "Remove Gift Button",
      description = "Remove gift button.",
      default = true
   )]
   gift:                  bool,
   #[setting(
      key = "removeAudioMenus",
      title = "Remove Audio Menus",
      description = "Remove menus next to mute and deafen buttons.",
      default = true
   )]
   audio_menus:           bool,
   #[setting(
      key = "removeButtonTooltips",
      title = "Remove Button Tooltips",
      description = "Remove button tooltips.",
      default = false
   )]
   tooltips:              bool,
   #[setting(
      key = "removeAccountPopoutBadges",
      title = "Remove Account Popout Badges",
      description = "Remove badges from the account popout.",
      default = false
   )]
   badges:                bool,
   #[setting(
      key = "removeAccountPopoutOrbs",
      title = "Remove Account Popout Orbs",
      description = "Remove orbs from the account popout.",
      default = false
   )]
   orbs:                  bool,
   #[setting(
      key = "removeInvisibleWarning",
      title = "Remove Invisible Warning",
      description = "Remove the invisible status warning from the account popout.",
      default = false
   )]
   invisible_warning:     bool,
}

impl Options {
   /// The keys to take off everyone. A tag only goes with its data, which
   /// does not come back, where the client can't `hide` it.
   fn stripped(&self, hides_tags: bool) -> Vec<String> {
      [
         (self.nameplates, "nameplate"),
         (self.clan_tags && !hides_tags, "primary_guild"),
      ]
      .into_iter()
      .filter(|(on, _)| *on)
      .map(|(_, key)| key.to_owned())
      .collect()
   }

   fn rules(&self) -> String {
      let mut rules = String::new();
      for (on, elements) in [
         (self.decorations, "Avatar #decoration"),
         (self.clan_tags, "ClanTag > div"),
         (self.library, "#dm-library-link"),
         (
            self.family_center,
            "#dm-family-center-link, #dm-list-box #family-center",
         ),
         (
            self.boosts,
            "#boost-goal, #boost-goal-*, #channel-list-boost-goal",
         ),
         (
            self.billing,
            r"#us-Nitro, #us-Server\ Boost, #us-Subscriptions, #us-Gift\ Inventory, #us-Billing",
         ),
         (self.audio_menus, "#mute-chevron, #deafen-chevron"),
         (self.tooltips, "#mute-tip, #deafen-tip"),
         (self.badges, "#account-badges-list-item"),
         (
            self.orbs,
            "#account-orbs-list-item, #account-orb-wallet, #account-orb-wallet-*",
         ),
         (self.invisible_warning, "#acct-status-caution"),
      ] {
         if on {
            let _ = writeln!(rules, "{elements} {{ display: none; }}");
         }
      }
      if self.clan_tags {
         // A tag is a container only while accessibility is on.
         rules.push_str(
            "ClanTag::image { display: none; }\nClanTag::box { background: transparent; \
             }\nClanTag::text { color: transparent; }\n",
         );
      }
      if self.audio_menus {
         // Without its menu a button is round on both sides again.
         rules.push_str("#mute-button, #deafen-button { border-radius: 8px; }\n");
      }
      rules
   }

   fn hidden(&self) -> Vec<&'static str> {
      [
         (self.shop, "dm.nitro"),
         (self.shop, "dm.shop"),
         (self.quests, "dm.quests"),
         (self.gift, "composer.gift"),
      ]
      .into_iter()
      .filter_map(|(on, id)| on.then_some(id))
      .collect()
   }
}

#[derive(Default)]
struct State {
   options:   Option<Options>,
   look:      Option<Look>,
   held:      Vec<(&'static str, Held)>,
   tags:      Option<Held>,
   events:    Vec<Subscription>,
   responses: Vec<Interceptor>,
   profile:   Option<Interceptor>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

impl State {
   fn sync(&mut self, options: Options) {
      let rules = options.rules();
      self.look = if rules.is_empty() {
         None
      } else {
         element_rules(&rules)
            .inspect_err(|err| {
               let why = match err {
                  LookError::Failed(why) => why,
                  LookError::NotOnThisPlatform => "not in this Discord build",
               };
               write(Level::Warn, &format!("hiding elements: {why}"));
            })
            .ok()
      };

      let wanted = options.hidden();
      self.held.retain(|(id, _)| wanted.contains(id));
      for id in wanted {
         if self.held.iter().any(|(known, _)| *known == id) {
            continue;
         }
         match hide(id) {
            Ok(held) => self.held.push((id, held)),
            Err(err) => write(Level::Info, &format!("{id}: {}", err.name())),
         }
      }

      if !options.clan_tags {
         self.tags = None;
      } else if self.tags.is_none() {
         self.tags = take(Tweak::HideServerTags.name())
            .inspect_err(|err| write(Level::Warn, &format!("server tags: {}", err.name())))
            .ok();
      }

      let people = !options.stripped(self.tags.is_some()).is_empty();
      if !people {
         self.events.clear();
         self.responses.clear();
      } else if self.events.is_empty() {
         self.listen();
      }
      if !(people || options.effects || options.frames) {
         self.profile = None;
      } else if self.profile.is_none() {
         self.profile = Some(answers(Hook::Profile, Api::Profile));
      }
      self.options = Some(options);
   }

   fn listen(&mut self) {
      for event in EVENTS {
         match intercept(Hook::People.into(), event, Filter {
            channel: None,
            guild:   None,
            author:  None,
         }) {
            Ok(subscription) => self.events.push(subscription),
            Err(err) => {
               write(
                  Level::Info,
                  &format!("{event} stays as it is: {}", err.name()),
               )
            },
         }
      }
      self.responses = RESPONSES
         .into_iter()
         .map(|api| answers(Hook::People, api))
         .collect();
   }

   fn strip(&self, json: &Value) {
      let keys = self
         .options
         .as_ref()
         .map(|options| options.stripped(self.tags.is_some()))
         .unwrap_or_default();
      if !keys.is_empty() {
         json.remove_deep(&keys, None);
      }
   }

   fn strip_profile(&self, json: &Value) {
      let Some(options) = &self.options else {
         return;
      };
      for part in ["user_profile", "guild_member_profile"] {
         let Some(profile) = json.get(part) else {
            continue;
         };
         if options.effects {
            profile.remove("profile_effect");
         }
         let Some(collectibles) = profile.get("collectibles") else {
            continue;
         };
         let items = collectibles.items();
         let kept = items
            .iter()
            .filter(|item| {
               match item.get("type").and_then(|kind| kind.unsigned()) {
                  Some(EFFECT) => !options.effects,
                  Some(FRAME) => !options.frames,
                  _ => true,
               }
            })
            .map(Value::to_text)
            .collect::<Vec<_>>();
         if kept.len() < items.len() {
            profile.set("collectibles", &format!("[{}]", kept.join(",")));
         }
      }
   }
}

fn answers(hook: Hook, api: Api) -> Interceptor {
   intercept_responses(hook.into(), &Route {
      method:   None,
      endpoint: api.into(),
   })
}

struct Declutter;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   settings: Options,
   grants: [discord_write, gateway, rewrite],
   description: "Cleans up Discord by removing non-essential UI elements like profile effects, shop tabs, boosts, and more.",
   version: "1.1.0",
   min_sunbird: "2027.01.02.0130",
   author: "Leon135, prism, Kyuuhachi, SomeAspy",
)]
impl Plugin for Declutter {
   async fn init() -> Result<(), String> {
      STATE.with_borrow_mut(|state| state.sync(Options::load()));
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      STATE.with_borrow_mut(|state| state.sync(options));
   }

   fn rewrite(_tag: Hook, payload: &Payload) -> Verdict {
      STATE.with_borrow(|state| state.strip(&payload.json()));
      Verdict::Keep
   }

   async fn discord_rewrite_response(
      tag: Hook,
      _request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if (200..300).contains(&status) {
         let json = body.json()?;
         STATE.with_borrow(|state| {
            state.strip(&json);
            if tag == Hook::Profile {
               state.strip_profile(&json);
            }
         });
      }
      None
   }
}
