//! Port of Vencord's UserMessagesPronouns by Tyman, TheKodeToad, V and Elvyra.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/userMessagesPronouns
//!
//! Like the original it knows the pronouns of the profiles Discord loads and
//! never asks for one itself.

use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Route,
      observe,
   },
   entities::Body,
   host::{
      current_user,
      defer,
      sleep,
   },
   json::Value,
   surfaces::call,
   ui::{
      Decorator,
      Piece,
      Rendered,
      current_place,
      decorate,
      discord_texts,
   },
};
use sunbird_sdk::{
   Api,
   Decoration,
   DecorationsOp,
   Detail,
   PieceDetail,
   Surface,
};

const WATCH_MS: u32 = 500;
/// Discord's key for the tooltip's text, and it in English.
const TOOLTIP: (&str, &str) = ("USER_PROFILE_PRONOUNS", "Pronouns");
/// The looks at the open server between those on which the tooltip's text is
/// asked for, since the language can change, and an early one, since a client
/// that is still starting answers in English.
const TOOLTIP_EVERY: u32 = 120;
const TOOLTIP_EARLY: u32 = 20;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Author,
   Profile,
   Saved,
   Watch,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum PronounsFormat {
   #[choice(value = "LOWERCASE", label = "Lowercase")]
   Lowercase,
   #[choice(value = "CAPITALIZED", label = "Capitalized")]
   Capitalized,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "pronounsFormat",
      title = "Pronouns Format",
      description = "The format for pronouns to appear in chat",
      default = PronounsFormat::Lowercase
   )]
   format:    PronounsFormat,
   #[setting(
      key = "showSelf",
      title = "Show Self",
      description = "Enable or disable showing pronouns for yourself",
      default = true
   )]
   show_self: bool,
}

#[derive(Default)]
struct State {
   /// The pronouns of each loaded profile, by user and, for a server's
   /// profile, server.
   pronouns:  HashMap<(u64, Option<u64>), String>,
   lowercase: bool,
   show_self: bool,
   guild:     Option<u64>,
   /// The tooltip in Discord's language, once it is known.
   tooltip:   Option<String>,
   /// Whether the last answer for it was in English.
   english:   bool,
   decorator: Option<Decorator>,
   observers: Vec<Interceptor>,
}

impl State {
   fn apply(&mut self, options: &Options) {
      self.lowercase = options.format == PronounsFormat::Lowercase;
      self.show_self = options.show_self;
      self.redraw(None);
   }

   fn redraw(&self, user: Option<u64>) {
      if let Some(decorator) = &self.decorator {
         decorator.invalidate(user);
      }
   }

   fn keep(&mut self, user: u64, guild: Option<u64>, profile: &Value) {
      let pronouns = profile
         .get("pronouns")
         .and_then(|pronouns| pronouns.text())
         .unwrap_or_default();
      if pronouns.is_empty() {
         self.pronouns.remove(&(user, guild));
      } else {
         self.pronouns.insert((user, guild), pronouns);
      }
   }

   fn text(&self, user: u64) -> Option<String> {
      if !self.show_self && current_user() == Some(user) {
         return None;
      }
      let pronouns = self
         .guild
         .and_then(|guild| self.pronouns.get(&(user, Some(guild))))
         .or_else(|| self.pronouns.get(&(user, None)))?
         .trim()
         .replace('\n', "");
      let pronouns = if self.lowercase {
         pronouns.to_lowercase()
      } else {
         pronouns
      };
      (!pronouns.is_empty()).then(|| format!("\u{2022} {pronouns}"))
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn learn(user: u64, body: &Value) {
   let flag = |key: &str| {
      body
         .get("user")
         .and_then(|user| user.get(key)?.boolean())
         .unwrap_or(false)
   };
   if flag("bot") || flag("system") {
      return;
   }
   STATE.with_borrow_mut(|state| {
      if let Some(profile) = body.get("user_profile") {
         state.keep(user, None, &profile);
      }
      if let Some(profile) = body.get("guild_member_profile")
         && let Some(guild) = profile.get("guild_id").and_then(|id| id.unsigned())
      {
         state.keep(user, Some(guild), &profile);
      }
      state.redraw(Some(user));
   });
}

/// Keeps what the user just saved on a profile of their own, whose answer is
/// that profile alone.
fn learn_saved(path: &str, profile: &Value) {
   let Some(user) = current_user() else {
      return;
   };
   if profile.get("pronouns").is_none() {
      return;
   }
   let guild = match path.strip_prefix("/guilds/") {
      Some(rest) => {
         let Some(guild) = rest.split('/').next().and_then(|id| id.parse().ok()) else {
            return;
         };
         Some(guild)
      },
      None => None,
   };
   STATE.with_borrow_mut(|state| {
      state.keep(user, guild, profile);
      state.redraw(Some(user));
   });
}

/// Learns the tooltip in the language Discord shows.
fn learn_tooltip() {
   let (key, english) = TOOLTIP;
   let tooltip = discord_texts(&[(key.to_owned(), english.to_owned())])
      .into_iter()
      .next()
      .filter(|text| text != english);
   STATE.with_borrow_mut(|state| {
      // A busy client answers in English too, so it takes two in a row.
      let sure = tooltip.is_some() || state.english;
      state.english = tooltip.is_none();
      if sure && state.tooltip != tooltip {
         state.tooltip = tooltip;
         state.redraw(None);
      }
   });
}

struct UserMessagesPronouns;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   settings: Options,
   grants: [discord_read, surfaces],
   description: "Adds pronouns to chat user messages",
   version: "1.0.1",
   author: "Tyman, TheKodeToad, V, Elvyra",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for UserMessagesPronouns {
   async fn init() -> Result<(), String> {
      let decorator = decorate(Hook::Author.into(), Decoration::AuthorName.name(), 0)
         .map_err(|err| format!("no text after names: {}", err.name()))?;
      let own_server_profile = Endpoint::Path(Pattern {
         prefix: "/guilds/".to_owned(),
         suffix: Some("/profile/@me".to_owned()),
      });
      let observers = [
         (Hook::Profile, Method::Get, Api::Profile.into()),
         (Hook::Saved, Method::Patch, Api::Profile.into()),
         (Hook::Saved, Method::Patch, own_server_profile),
      ]
      .into_iter()
      .map(|(hook, method, endpoint)| {
         observe(hook.into(), &Route {
            method: Some(method),
            endpoint,
         })
      })
      .collect();
      STATE.with_borrow_mut(|state| {
         state.decorator = Some(decorator);
         state.observers = observers;
         state.guild = current_place().guild;
         state.apply(&Options::load());
      });
      defer(Hook::Watch.into(), 0);
      Ok(())
   }

   /// Follows the open server, whose profiles' pronouns go before the main
   /// ones.
   async fn deferred(_tag: Hook, _id: u64) {
      let mut looks = 0_u32;
      loop {
         if looks == TOOLTIP_EARLY || looks.is_multiple_of(TOOLTIP_EVERY) {
            learn_tooltip();
         }
         looks = looks.wrapping_add(1);
         sleep(WATCH_MS).await;
         let guild = current_place().guild;
         STATE.with_borrow_mut(|state| {
            if state.guild != guild {
               state.guild = guild;
               if state.pronouns.keys().any(|(_, guild)| guild.is_some()) {
                  state.redraw(None);
               }
            }
         });
      }
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      STATE.with_borrow_mut(|state| state.apply(&options));
   }

   async fn account_switched(_user: u64) {
      STATE.with_borrow(|state| state.redraw(None));
   }

   async fn discord_response(tag: Hook, request: Request, status: u16, body: &Body) {
      if !(200..300).contains(&status) {
         return;
      }
      let Some(body) = body.json() else {
         return;
      };
      match tag {
         Hook::Profile => {
            if let Some(user) = request.user {
               learn(user, &body);
            }
         },
         Hook::Saved => learn_saved(&request.path, &body),
         Hook::Author | Hook::Watch => {},
      }
   }

   fn render(_tag: Hook, user: u64) -> Option<Rendered> {
      let (text, tooltip) = STATE.with_borrow(|state| {
         let tooltip = state.tooltip.clone();
         Some((
            state.text(user)?,
            tooltip.unwrap_or_else(|| TOOLTIP.1.to_owned()),
         ))
      })?;
      let detail = Detail {
         pieces: &[PieceDetail {
            tooltip: Some(&tooltip),
            // Where a theme lacks it the host takes the time's own color.
            color: Some("chat-text-muted"),
            ..PieceDetail::default()
         }],
         after_time: true,
         ..Detail::default()
      };
      // Older hosts draw them after the name.
      let _ = call(
         Surface::Decorations.name(),
         DecorationsOp::Detail.name(),
         &detail.json(),
      );
      Some(Rendered {
         pieces: vec![Piece {
            text,
            color: None,
            icons: Vec::new(),
         }],
         tint:   None,
      })
   }
}
