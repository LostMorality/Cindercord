//! Port of Equicord's MessageTranslate by creations.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/messageTranslate

mod service;

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use sunbird::plugin::{
   entities::Message,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      find_message,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   ui::{
      Decorator,
      Piece,
      Rendered,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   Event,
   MessageBodyKind,
   MessageBodyOp,
   Surface,
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum ShowOriginal {
   #[choice(value = "no-orig", label = "Don't show original.")]
   No,
   #[choice(value = "orig-in-subtext", label = "Show original in subtext")]
   InSubtext,
   #[choice(
      value = "trans-in-subtext",
      label = "Show original message, translation in subtext"
   )]
   TranslationInSubtext,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "targetLanguage",
      title = "Target Language",
      description = "Target language code for translations (e.g. en, es, fr, de, ja).",
      default = "en"
   )]
   target_language:        String,
   #[setting(
      key = "excludedLanguages",
      title = "Excluded Languages",
      description = "Language codes to exclude from translation (e.g. en, es, fr, de, ja).",
      default = "en"
   )]
   excluded_languages:     String,
   #[setting(
      key = "marks:confidenceRequirement",
      title = "",
      description = "0,0.1,0.2,0.3,0.4,0.5,0.6,0.7,0.8,0.9,1"
   )]
   _confidence_marks:      (),
   #[setting(
      key = "confidenceRequirement",
      title = "Confidence Requirement",
      description = "Minimum confidence (0 to 1) required to show a translation.",
      min = 0.0,
      max = 1.0,
      step = 0.1,
      default = 0.8
   )]
   confidence_requirement: f64,
   #[setting(
      key = "autoTranslate",
      title = "Auto Translate",
      description = "Automatically translate messages as they appear.",
      default = true
   )]
   auto_translate:         bool,
   #[setting(
      key = "skipOwnMessages",
      title = "Skip Own Messages",
      description = "Do not translate your own messages.",
      default = true
   )]
   skip_own_messages:      bool,
   #[setting(
      key = "skipBotMessages",
      title = "Skip Bot Messages",
      description = "Do not translate bot messages.",
      default = false
   )]
   skip_bot_messages:      bool,
   #[setting(
      key = "ignoredGuilds",
      title = "Ignored Guilds",
      description = "Comma-separated list of server IDs to not translate in.",
      default = ""
   )]
   ignored_guilds:         String,
   #[setting(
      key = "ignoredChannels",
      title = "Ignored Channels",
      description = "Comma-separated list of channel IDs to not translate in.",
      default = ""
   )]
   ignored_channels:       String,
   #[setting(
      key = "ignoredUsers",
      title = "Ignored Users",
      description = "Comma-separated list of user IDs to not translate.",
      default = ""
   )]
   ignored_users:          String,
   #[setting(
      key = "showIndicator",
      title = "Show Indicator",
      description = "Append a small (translated) indicator to translated messages.",
      default = true
   )]
   show_indicator:         bool,
   #[setting(
      key = "showOriginal",
      title = "Show Original",
      description = "Show the original and translated text.",
      default = ShowOriginal::No
   )]
   show_original:          ShowOriginal,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Drawn,
   Under,
   Updated,
}

struct Translation {
   original:   String,
   translated: String,
   source:     String,
}

/// Translations kept, past which all are asked for anew.
const KEPT: usize = 4096;

#[derive(Default)]
struct State {
   cache:       HashMap<u64, Translation>,
   /// The newest text of each message whose translation was asked for.
   in_progress: HashMap<u64, String>,
   /// Texts there is no translation to show for, by message.
   failed:      HashMap<u64, String>,
   /// Messages whose translation shows.
   shown:       HashSet<u64>,
   /// Messages looked at because they were drawn, where the host does not tell
   /// their texts.
   asked:       HashSet<u64>,
   /// Tells the texts drawn, and lets others be drawn in their place.
   bodies:      Option<Listener>,
   under:       Option<Decorator>,
   _updates:    Option<Subscription>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

fn listed(list: &str, item: &str) -> bool {
   list
      .split(',')
      .any(|part| !item.is_empty() && part.trim().to_lowercase() == item)
}

/// The server `channel` is in, from the key its row has in the cache.
async fn guild_of(channel: u64) -> Option<u64> {
   let rows = sql(
      "SELECT k FROM channels WHERE k LIKE ? LIMIT 1".to_owned(),
      vec![format!("%:{channel:020}")],
   )
   .await
   .ok()?;
   let Cell::Text(key) = rows.rows.first()?.first()? else {
      return None;
   };
   key.split_once(':')?
      .0
      .parse()
      .ok()
      .filter(|&guild| guild != 0)
}

async fn wanted(message: &Message, options: &Options) -> bool {
   let author = message.author();
   let user = author.as_ref().and_then(|author| author.id());
   let channel = message.channel();
   if options.skip_own_messages && user.is_some() && user == current_user()
      || options.skip_bot_messages && author.is_some_and(|author| author.bot())
      || user.is_some_and(|user| listed(&options.ignored_users, &user.to_string()))
      || channel.is_some_and(|channel| listed(&options.ignored_channels, &channel.to_string()))
   {
      return false;
   }
   if options.ignored_guilds.trim().is_empty() {
      return true;
   }
   let guild = match (message.guild(), channel) {
      (Some(guild), _) => Some(guild),
      (None, Some(channel)) => guild_of(channel).await,
      (None, None) => None,
   };
   guild.is_none_or(|guild| !listed(&options.ignored_guilds, &guild.to_string()))
}

/// What Google makes of `text`, `None` when it is not to be shown.
async fn ask(text: &str, options: &Options) -> Option<Translation> {
   let target = options.target_language.trim().to_lowercase();
   let answer = service::translate(text, &target)
      .await
      .inspect_err(|err| write(Level::Error, &format!("Translation failed: {err}")))
      .ok()?;
   let source = answer.source.trim().to_lowercase();
   let unsure = answer
      .confidence
      .is_some_and(|confidence| confidence < options.confidence_requirement);
   if source == target
      || unsure
      || listed(&options.excluded_languages, &source)
      || answer.text.is_empty()
      || answer.text == text
   {
      return None;
   }
   Some(Translation {
      original:   text.to_owned(),
      translated: answer.text,
      source:     answer.source,
   })
}

/// Takes in that message `id` is on screen and says `content`.
async fn drawn(id: u64, mut content: String, message: &Message) {
   loop {
      let options = Options::load();
      if !options.auto_translate || content.is_empty() || !wanted(message, &options).await {
         return;
      }
      let known = STATE.with_borrow_mut(|state| {
         if state
            .cache
            .get(&id)
            .is_some_and(|known| known.original != content)
         {
            state.cache.remove(&id);
            state.failed.remove(&id);
         }
         if state.failed.get(&id) == Some(&content) {
            return None;
         }
         let known = state.cache.contains_key(&id);
         (known || state.in_progress.insert(id, content.clone()).is_none()).then_some(known)
      });
      match known {
         None => return,
         Some(true) => {
            show(id);
            return;
         },
         Some(false) => {},
      }
      let translation = ask(&content, &options).await;
      // The message may have been edited meanwhile, or the settings changed.
      let Some(newest) = STATE.with_borrow_mut(|state| {
         if let Some(translation) = translation {
            if state.cache.len() >= KEPT {
               state.cache.clear();
            }
            state.cache.insert(id, translation);
         } else {
            if state.failed.len() >= KEPT {
               state.failed.clear();
            }
            state.failed.insert(id, content);
         }
         state.in_progress.remove(&id)
      }) else {
         return;
      };
      content = newest;
   }
}

fn show(id: u64) {
   let options = Options::load();
   if !options.auto_translate {
      return;
   }
   let body = STATE.with_borrow_mut(|state| {
      let translation = state.cache.get(&id)?;
      state.shown.insert(id);
      (state.bodies.is_some() && options.show_original != ShowOriginal::TranslationInSubtext)
         .then(|| translation.translated.clone())
   });
   if let Some(body) = body {
      let args = format!(
         r#"{{"message":"{id}","blocks":[{{"text":{}}}]}}"#,
         body.to_json()
      );
      if let Err(err) = call(
         Surface::MessageBody.name(),
         MessageBodyOp::Set.name(),
         &args,
      ) {
         write(Level::Warn, &format!("the text stays: {}", err.name()));
      }
   }
   invalidate(Some(id));
}

fn invalidate(id: Option<u64>) {
   STATE.with_borrow(|state| {
      if let Some(under) = &state.under {
         under.invalidate(id);
      }
   });
}

/// Draws every message anew by the settings as they are now.
fn redraw() {
   let bodies = STATE.with_borrow_mut(|state| {
      state.shown.clear();
      state.asked.clear();
      state.bodies.is_some()
   });
   if bodies
      && let Err(err) = call(
         Surface::MessageBody.name(),
         MessageBodyOp::Forget.name(),
         "{}",
      )
   {
      write(Level::Warn, &format!("the texts stay: {}", err.name()));
   }
   invalidate(None);
}

/// `text` as Discord's small muted lines.
fn subtext(text: &str) -> String {
   text
      .lines()
      .filter(|line| !line.trim().is_empty())
      .map(|line| format!("-# {line}"))
      .collect::<Vec<_>>()
      .join("\n")
}

struct MessageTranslate;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   settings: Options,
   grants: [http, gateway, surfaces],
   description: "Auto translate messages to your language with caching, per-channel toggles, and more options.",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "creations",
)]
impl Plugin for MessageTranslate {
   async fn init() -> Result<(), String> {
      let under = decorate(
         Hook::Under.into(),
         Decoration::MessageContentMarkup.name(),
         0,
      )?;
      let updates = subscribe(Hook::Updated.into(), Event::MessageUpdate.name(), Filter {
         channel: None,
         guild:   None,
         author:  None,
      })?;
      let bodies = listen(
         Hook::Drawn.into(),
         Surface::MessageBody.name(),
         MessageBodyKind::Drawn.name(),
         "null",
      )
      .inspect_err(|err| {
         write(
            Level::Warn,
            &format!("translations go under the messages: {}", err.name()),
         );
      })
      .ok();
      STATE.with_borrow_mut(|state| {
         state.under = Some(under);
         state.bodies = bodies;
         state._updates = Some(updates);
      });
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, _options: Options) {
      match key {
         OptionsKey::TargetLanguage
         | OptionsKey::ExcludedLanguages
         | OptionsKey::ConfidenceRequirement => {},
         _ => redraw(),
      }
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      let read = || {
         let payload = Value::parse(&payload)?;
         Some((
            payload.get("message")?.unsigned()?,
            payload.get("content")?.text()?,
         ))
      };
      if let Some((id, content)) = read()
         && let Some(message) = find_message(id).await
      {
         drawn(id, content, &message).await;
      }
   }

   async fn deferred(_tag: Hook, id: u64) {
      if let Some(message) = find_message(id).await {
         drawn(id, message.content().unwrap_or_default(), &message).await;
      }
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let Some((id, content)) = payload
         .message()
         .and_then(|message| Some((message.id()?, message.content()?)))
      else {
         return;
      };
      let changed = STATE.with_borrow_mut(|state| {
         let old = state
            .cache
            .get(&id)
            .is_some_and(|known| known.original != content);
         if old {
            state.cache.remove(&id);
            state.shown.remove(&id);
         }
         state.asked.remove(&id);
         if let Some(newest) = state.in_progress.get_mut(&id) {
            *newest = content;
         }
         old
      });
      if changed {
         invalidate(Some(id));
      }
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      let options = Options::load();
      let lines = STATE.with_borrow_mut(|state| {
         if !state.shown.contains(&id) {
            if state.bodies.is_none() && options.auto_translate && state.asked.insert(id) {
               defer(Hook::Drawn.into(), id);
            }
            return None;
         }
         let translation = state.cache.get(&id)?;
         let mut lines = Vec::new();
         match options.show_original {
            ShowOriginal::InSubtext if state.bodies.is_some() => {
               lines.push(subtext(&translation.original));
            },
            ShowOriginal::No if state.bodies.is_some() => {},
            _ => lines.push(subtext(&translation.translated)),
         }
         if options.show_indicator {
            lines.push(format!("-# *translated from {}*", translation.source));
         }
         Some(lines)
      })?;
      (!lines.is_empty()).then(|| {
         Rendered {
            pieces: vec![Piece {
               text:  lines.join("\n"),
               color: None,
               icons: vec![],
            }],
            tint:   None,
         }
      })
   }
}
