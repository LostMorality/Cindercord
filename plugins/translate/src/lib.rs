//! `Translate`, a port of Vencord's.

mod dialogs;
mod languages;
mod service;

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::HashMap,
};

use exports::sunbird::plugin::{
   discord_write_handler::RequestVerdict,
   ui_handler::Event as UiEvent,
};
use languages::Language;
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
   },
   discord_write::{
      hold_request,
      intercept_requests,
      release_request,
   },
   entities::{
      Body,
      Message,
   },
   host::{
      defer,
      running_on,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   messages::is_preview,
   settings::{
      self,
      Kind,
      Select,
      Spec,
   },
   storage,
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::{
      Icon,
      Place,
      Platform,
   },
   ui::{
      Action,
      Button,
      ButtonStyle,
      Choice as UiChoice,
      ClickSpot,
      Component,
      Decorator,
      Glyph,
      GlyphArt,
      MenuSide,
      MessageAction,
      Mounted,
      Node,
      Piece,
      Rendered,
      UiError,
      add_message_action,
      add_message_button,
      add_message_click,
      clicked_on,
      decorate,
      keys_held,
      mount,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   ComposerKind,
   ComposerOp,
   Decoration,
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Detail,
   MenuRow,
   PieceDetail,
   Slot,
   Surface,
   WindowOp,
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Service {
   #[choice(value = "google", label = "Google Translate")]
   Google,
   #[choice(value = "deepl", label = "DeepL Free - API key required")]
   Deepl,
   #[choice(value = "deepl-pro", label = "DeepL Pro - API key required")]
   DeeplPro,
   #[choice(value = "kagi", label = "Kagi Translate - API key required")]
   Kagi,
}

impl Service {
   const fn languages(self) -> &'static [Language] {
      match self {
         Self::Google => &languages::GOOGLE,
         Self::Deepl | Self::DeeplPro => &languages::DEEPL,
         Self::Kagi => &languages::KAGI,
      }
   }

   /// What `setting` is until the user picks a language.
   const fn default_language(self, setting: LanguageSetting) -> &'static str {
      let deepl = matches!(self, Self::Deepl | Self::DeeplPro);
      match (setting.is_input(), deepl) {
         (true, false) => "auto",
         (true, true) => "",
         (false, false) => "en",
         (false, true) => "en-us",
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "service",
      title = "Service",
      description = "Translation provider",
      default = Service::Google
   )]
   service:                     Service,
   #[setting(
      key = "deeplApiKey",
      title = "DeepL API Key",
      description = "Your DeepL API key (from deepl.com/your-account)",
      default = "",
      secret
   )]
   deepl_api_key:               String,
   #[setting(
      key = "kagiToken",
      title = "Kagi Session",
      description = "Your Kagi session token (from kagi.com/settings?p=user_details)",
      default = "",
      secret
   )]
   kagi_session:                String,
   #[setting(
      key = "autoTranslate",
      title = "Auto Translate",
      description = "Automatically translate your messages before sending. You can also \
                     Shift+click or right-click the translate button to toggle this",
      default = false
   )]
   auto_translate:              bool,
   #[setting(
      key = "showAutoTranslateTooltip",
      title = "Show Auto Translate Tooltip",
      description = "Show a tooltip on the chat bar button when a message is auto-translated",
      default = true
   )]
   show_auto_translate_tooltip: bool,
}

const SERVICE: &str = "service";
const AUTO_TRANSLATE: &str = "autoTranslate";
const AUTO_TRANSLATE_TITLE: &str = "Auto Translate";
const AUTO_TRANSLATE_TEXT: &str = "Automatically translate your messages before sending. You can \
                                   also Shift+click or right-click the translate button to toggle \
                                   this";
const MANAGE: &str = "manageTranslateSettings";
/// Storage: the user asked not to be told what Auto Translate does again.
const DISMISSED_ALERT: &str = "dismissedAutoTranslateAlert";
/// Storage: the settings of the plugin's earlier page were carried over.
const MOVED: &str = "movedSettings";
const MAX_NOTES: usize = 512;
/// `green-360`, the button's color while Auto Translate is on.
const GREEN: u32 = 0x0023_A55A;
/// `text-muted` in the dark theme, where markup takes no theme variable.
const MUTED: u32 = 0xFF94_9BA4;

/// The original's icon, as much larger than the chat bar's own as fits.
const TRANSLATE_ICON: &str = concat!(
   r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="18 114 924 924">"##,
   r##"<path fill="currentColor" d="m475 976 181-480h82l186 480h-87l-41-126H604l-47 126h-82Zm151"##,
   r##"-196h142l-70-194h-2l-70 194Zm-466 76-55-55 204-204q-38-44-67.5-88.5T190 416h87q17 33 37.5 "##,
   r##"62.5T361 539q45-47 75-97.5T487 336H40v-80h280v-80h80v80h280v80H567q-22 69-58.5 135.5T419 5"##,
   r##"98l98 99-30 81-127-122-200 200Z"/></svg>"##,
);

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Notes,
   Row,
   Hover,
   Send,
   ChatButton,
   ButtonContext,
   Dialog,
   ReceivedInput,
   ReceivedOutput,
   SentInput,
   SentOutput,
   AutoTranslate,
   Alert,
   AlertCheckbox,
   AlertOk,
   AlertDisable,
}

/// A language the original keeps in a hidden setting, here in storage.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LanguageSetting {
   ReceivedInput,
   ReceivedOutput,
   SentInput,
   SentOutput,
}

impl LanguageSetting {
   const ALL: [Self; 4] = [
      Self::ReceivedInput,
      Self::ReceivedOutput,
      Self::SentInput,
      Self::SentOutput,
   ];

   const fn key(self) -> &'static str {
      match self {
         Self::ReceivedInput => "receivedInput",
         Self::ReceivedOutput => "receivedOutput",
         Self::SentInput => "sentInput",
         Self::SentOutput => "sentOutput",
      }
   }

   const fn description(self) -> &'static str {
      match self {
         Self::ReceivedInput => "Language incoming messages are translated from",
         Self::ReceivedOutput => "Language incoming messages are translated to",
         Self::SentInput => "Language your messages are translated from",
         Self::SentOutput => "Language your messages are translated to",
      }
   }

   const fn is_input(self) -> bool {
      matches!(self, Self::ReceivedInput | Self::SentInput)
   }

   const fn hook(self) -> Hook {
      match self {
         Self::ReceivedInput => Hook::ReceivedInput,
         Self::ReceivedOutput => Hook::ReceivedOutput,
         Self::SentInput => Hook::SentInput,
         Self::SentOutput => Hook::SentOutput,
      }
   }

   fn load(self, service: Service) -> String {
      storage::get(self.key())
         .and_then(|json| Value::parse(&json)?.text())
         .unwrap_or_else(|| service.default_language(self).to_owned())
   }

   fn save(self, language: &str) {
      save(self.key(), &language.to_owned().to_json());
   }
}

fn save(key: &str, json: &str) {
   if let Err(err) = storage::set(key, json) {
      write(Level::Warn, &format!("saving {key}: {}", err.name()));
   }
}

/// Back to the service's own languages, as when another service is picked.
fn reset_languages() {
   for setting in LanguageSetting::ALL {
      storage::delete(setting.key());
   }
}

/// Which of the two sets of languages a translation uses.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
   Received,
   Sent,
}

struct Translation {
   text: String,
   /// The name of the language it was in.
   from: String,
}

struct ChatButton {
   node:     Node,
   _mounted: Mounted,
}

#[derive(Default)]
struct State {
   notes:     Vec<(u64, Note)>,
   /// Whether a note draws in pieces, its Dismiss pressable on its own.
   pieces:    bool,
   decorator: Option<Decorator>,
   button:    Option<ChatButton>,
   languages: Option<dialogs::Languages>,
   alert:     Option<dialogs::Alert>,
   /// The messages held back while they are translated, by token.
   held:      HashMap<u64, String>,
   _actions:  Vec<Action>,
   _click:    Option<Mounted>,
   _context:  Option<Listener>,
   _send:     Option<Interceptor>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static NEXT: Cell<u64> = const { Cell::new(0) };
   /// The service the languages belong to.
   static LAST_SERVICE: Cell<Option<Service>> = const { Cell::new(None) };
}

/// Puts the settings page up, with each key only while its service is picked.
fn define_page(service: Service) {
   let mut specs = Options::specs().to_vec();
   specs.retain(|spec| {
      match spec.key.as_str() {
         "deeplApiKey" => matches!(service, Service::Deepl | Service::DeeplPro),
         "kagiToken" => service == Service::Kagi,
         _ => true,
      }
   });
   specs.push(Spec {
      key:         MANAGE.to_owned(),
      title:       "Customize translation languages & Auto-Translate".to_owned(),
      description: None,
      kind:        Kind::Button(None),
   });
   settings::define(&specs);
}

/// Carries over the target language and the better Kagi model's users from the
/// plugin's earlier settings page, once.
fn move_old() {
   if storage::get(MOVED).is_some() {
      return;
   }
   let spec = |key: &str, kind| {
      Spec {
         key: key.to_owned(),
         title: key.to_owned(),
         description: None,
         kind,
      }
   };
   settings::define(&[
      spec("target", Kind::Text(String::new())),
      spec(
         SERVICE,
         Kind::Select(Select {
            options: ["google", "deepl", "deepl-pro", "kagi", "kagi-best"]
               .map(|value| {
                  settings::Choice {
                     value: value.to_owned(),
                     label: value.to_owned(),
                  }
               })
               .to_vec(),
            default: "google".to_owned(),
         }),
      ),
   ]);
   let text = |key| {
      match settings::get(key) {
         settings::Value::Text(text) => text.trim().to_owned(),
         _ => String::new(),
      }
   };
   let (target, service) = (text("target"), text(SERVICE));
   Options::define();
   let service = if service == "kagi-best" {
      LAST_SERVICE.set(Some(Service::Kagi));
      settings::set(SERVICE, &settings::Value::Text("kagi".to_owned()));
      Service::Kagi
   } else {
      service.parse().unwrap_or(Service::Google)
   };
   let known = service
      .languages()
      .iter()
      .find(|(code, _)| code.eq_ignore_ascii_case(&target));
   if let Some((code, _)) = known.filter(|(code, _)| !matches!(*code, "" | "auto")) {
      LanguageSetting::ReceivedOutput.save(code);
   }
   save(MOVED, "true");
}

/// What is selected in the open chat, where the host can tell.
fn selected_text() -> Option<String> {
   let answer = call(Surface::Window.name(), WindowOp::SelectedText.name(), "{}").ok()?;
   Value::parse(&answer)?.text().filter(|text| !text.is_empty())
}

/// The message's own text, else the forwarded message's, else the text AutoMod
/// reports.
fn message_text(message: &Message) -> String {
   let filled = |text: Option<String>| text.filter(|text| !text.is_empty());
   filled(message.content())
      .or_else(|| {
         let forwarded = message.snapshots().into_iter().next()?;
         filled(forwarded.content())
      })
      .or_else(|| {
         let embed = message
            .json()
            .get("embeds")?
            .items()
            .into_iter()
            .find(|embed| {
               embed
                  .get("type")
                  .and_then(|kind| kind.text())
                  .is_some_and(|kind| kind == "auto_moderation_message")
            })?;
         filled(embed.get("description")?.text())
      })
      .unwrap_or_default()
}

/// What Dismiss reports a press as.
const DISMISS: &str = "dismiss";

/// A translation under its message.
struct Note {
   text: String,
   from: String,
}

impl Note {
   /// The original's line in the pieces the client draws, having told it how.
   /// `None` where it draws none.
   fn pieces(&self) -> Option<Vec<Piece>> {
      let muted = PieceDetail {
         italic: true,
         color: Some("text-muted"),
         ..PieceDetail::default()
      };
      let detail = Detail {
         pieces: &[
            muted,
            muted,
            PieceDetail {
               color: Some("text-link"),
               press: Some(DISMISS),
               ..muted
            },
            muted,
         ],
         ..Detail::default()
      };
      call(
         Surface::Decorations.name(),
         DecorationsOp::Detail.name(),
         &detail.json(),
      )
      .ok()?;
      let piece = |text: String, icons| {
         Piece {
            text,
            color: Some(MUTED),
            icons,
         }
      };
      Some(vec![
         piece(self.text.clone(), vec![Glyph {
            art:   GlyphArt::Svg(TRANSLATE_ICON.to_owned()),
            color: None,
            uri:   None,
         }]),
         piece(format!("\n(translated from {} - ", self.from), Vec::new()),
         piece("Dismiss".to_owned(), Vec::new()),
         piece(")".to_owned(), Vec::new()),
      ])
   }
}

/// Puts `note` under message `id`, or takes the one there off.
fn show_under(id: u64, note: Option<Note>) {
   STATE.with_borrow_mut(|state| {
      state.notes.retain(|(key, _)| *key != id);
      if let Some(note) = note {
         state.notes.push((id, note));
         if state.notes.len() > MAX_NOTES {
            state.notes.remove(0);
         }
      }
      if let Some(decorator) = &state.decorator {
         decorator.invalidate(Some(id));
      }
   });
}

/// Whether the click `message_clicked` is asked about landed on Dismiss.
fn dismiss_pressed() -> bool {
   call(
      Surface::Decorations.name(),
      DecorationsOp::Pressed.name(),
      "null",
   )
   .is_ok_and(|pressed| pressed == format!("\"{DISMISS}\""))
}

/// Turns Auto Translate on or off.
fn set_auto_translate(on: bool) {
   settings::set(AUTO_TRANSLATE, &settings::Value::Switch(on));
}

/// As a press on the chat bar button does, which says what turning it on means
/// until the user asks not to be told.
fn toggle_auto_translate() {
   let on = !Options::load().auto_translate;
   set_auto_translate(on);
   if on && storage::get(DISMISSED_ALERT).as_deref() != Some("true") {
      STATE.with_borrow_mut(|state| state.alert = None);
      match dialogs::Alert::open() {
         Ok(alert) => STATE.with_borrow_mut(|state| state.alert = Some(alert)),
         Err(err) => write(Level::Warn, &format!("no dialog: {}", err.name())),
      }
   }
}

fn open_languages() {
   STATE.with_borrow_mut(|state| state.languages = None);
   match dialogs::Languages::open(&Options::load()) {
      Ok(dialog) => STATE.with_borrow_mut(|state| state.languages = Some(dialog)),
      Err(err) => write(Level::Warn, &format!("no dialog: {}", err.name())),
   }
}

fn button(auto_translate: bool) -> Component {
   Component::Button(Button {
      label:    "Open Translate Modal".to_owned(),
      icon:     Some(Icon::Svg(TRANSLATE_ICON.to_owned())),
      style:    ButtonStyle::Icon,
      active:   auto_translate,
      disabled: false,
   })
}

fn mount_button(auto_translate: bool) -> Option<ChatButton> {
   let node = Node::create(Hook::ChatButton.into(), &button(auto_translate))
      .inspect_err(|err| write(Level::Info, &format!("no chat bar button: {}", err.name())))
      .ok()?;
   let _ = node.set_active_color(Some(GREEN));
   match mount(Slot::ComposerActions.name(), &node) {
      Ok(mounted) => {
         Some(ChatButton {
            node,
            _mounted: mounted,
         })
      },
      Err(err) => {
         write(Level::Info, &format!("no chat bar button: {}", err.name()));
         None
      },
   }
}

/// The Translate row, also the hover button with its tooltip and icon.
fn translate_action() -> MessageAction {
   MessageAction {
      row:         UiChoice {
         label:  "Translate".to_owned(),
         icon:   Some(if matches!(running_on(), Platform::Android | Platform::Ios) {
            Icon::Mana("Language".to_owned())
         } else {
            Icon::Svg(TRANSLATE_ICON.replace("18 114 924 924", "0 96 960 960"))
         }),
         danger: false,
      },
      priority:    0,
      conditional: true,
      children:    vec![],
   }
}

/// Translates the held message `token` and lets it go, as it was where that
/// fails.
async fn send_translated(token: u64) {
   let Some(body) = STATE.with_borrow_mut(|state| state.held.remove(&token)) else {
      return;
   };
   if Options::load().show_auto_translate_tooltip {
      let tooltip = format!(
         r#"{{"tag":{},"text":"Auto Translate Enabled","ms":2000}}"#,
         u32::from(Hook::ChatButton)
      );
      // A toast where the client can't hold the button's tooltip open.
      if call(Surface::Composer.name(), ComposerOp::HoldTooltip.name(), &tooltip).is_err() {
         toast("Auto Translate Enabled");
      }
   }
   let translated = async {
      let message = Value::parse(&body)?;
      let content = message.get("content")?.text()?;
      let translation = service::translate(Direction::Sent, &content).await?;
      message
         .set("content", &translation.text.to_json())
         .then(|| message.to_text())
   }
   .await;
   release_request(token, translated.as_deref());
}

struct Translate;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [http, surfaces, messages, discord_write],
   description: "Translate messages with Google Translate, DeepL or Kagi.",
   version: "0.6.1",
   author: "amaanq",
   min_sunbird: "2027.01.02.0130",
)]
impl Plugin for Translate {
   async fn init() -> Result<(), String> {
      move_old();
      let options = Options::load();
      LAST_SERVICE.set(Some(options.service));
      define_page(options.service);

      let decorator = decorate(
         Hook::Notes.into(),
         Decoration::MessageContentMarkup.name(),
         0,
      )
      .or_else(|_| decorate(Hook::Notes.into(), Decoration::MessageContent.name(), 0))?;
      let row = add_message_action(Hook::Row.into(), &translate_action())?;
      // Phones have only the top of the menu to offer. Loaders without the name
      // refuse it, and the row stays at the end.
      if row.place(MenuSide::After, MenuRow::CopyText.name()) == Err(UiError::NotOnThisPlatform) {
         let _ = row.place(MenuSide::Before, MenuRow::First.name());
      }
      let mut actions = vec![row];
      // Phones have no hover bar.
      actions.extend(add_message_button(Hook::Hover.into(), &translate_action()).ok());
      let context = listen(
         Hook::ButtonContext.into(),
         Surface::Composer.name(),
         ComposerKind::ButtonContext.name(),
         "null",
      )
      .ok();
      let send = intercept_requests(Hook::Send.into(), &Route {
         method:   Some(Method::Post),
         endpoint: Api::Messages.into(),
      });
      let button = mount_button(options.auto_translate);
      let click = add_message_click(Hook::Notes.into()).ok();
      let parts = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      )
      .map(DecorationParts::new)
      .unwrap_or_default();
      STATE.with_borrow_mut(|state| {
         state.pieces = click.is_some() && parts.has(DecorationPart::ContentPieces);
         state.decorator = Some(decorator);
         state.button = button;
         state._actions = actions;
         state._click = click;
         state._context = context;
         state._send = Some(send);
      });
      Ok(())
   }

   async fn deferred(_tag: Hook, id: u64) {
      send_translated(id).await;
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      match key {
         OptionsKey::Service => {
            if LAST_SERVICE.replace(Some(options.service)) != Some(options.service) {
               reset_languages();
            }
            define_page(options.service);
         },
         OptionsKey::AutoTranslate => {
            STATE.with_borrow_mut(|state| {
               if let Some(chat) = &state.button {
                  let _ = chat.node.update(&button(options.auto_translate));
               }
               if let Some(dialog) = &state.languages {
                  dialog.set_auto_translate(options.auto_translate);
               }
            });
         },
         OptionsKey::DeeplApiKey
         | OptionsKey::KagiSession
         | OptionsKey::ShowAutoTranslateTooltip => {},
      }
   }

   async fn setting_pressed(key: String) {
      if key == MANAGE {
         open_languages();
      }
   }

   fn discord_request(_tag: Hook, _request: Request, body: &Body) -> RequestVerdict {
      if is_preview() || !Options::load().auto_translate {
         return RequestVerdict::Keep;
      }
      let filled = body
         .messages()
         .first()
         .and_then(Message::content)
         .is_some_and(|content| !content.is_empty());
      let Some(text) = filled.then(|| body.text()).flatten() else {
         return RequestVerdict::Keep;
      };
      let token = NEXT.get();
      if hold_request(token) {
         NEXT.set(token.wrapping_add(1));
         STATE.with_borrow_mut(|state| state.held.insert(token, text));
         defer(Hook::Send.into(), token);
      }
      RequestVerdict::Keep
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      let Some(payload) = Value::parse(&payload) else {
         return;
      };
      let ours = payload.get("tag").and_then(|tag| tag.unsigned())
         == Some(u64::from(u32::from(Hook::ChatButton)));
      if ours
         && payload
            .get("mouse")
            .and_then(|mouse| mouse.text())
            .as_deref()
            == Some("right")
      {
         toggle_auto_translate();
      }
   }

   async fn ui_event(tag: Hook, event: UiEvent, _place: Place) {
      match (tag, event) {
         (Hook::ChatButton, UiEvent::Press) => {
            if keys_held().is_some_and(|keys| keys.shift) {
               toggle_auto_translate();
            } else {
               open_languages();
            }
         },
         (Hook::Dialog, UiEvent::Dismissed) => {
            STATE.with_borrow_mut(|state| state.languages = None);
         },
         (Hook::AutoTranslate, UiEvent::Toggled(on)) => set_auto_translate(on),
         (Hook::Alert, UiEvent::Dismissed) | (Hook::AlertOk, UiEvent::Press) => {
            STATE.with_borrow_mut(|state| state.alert = None);
         },
         (Hook::AlertCheckbox, UiEvent::Toggled(on)) => {
            save(DISMISSED_ALERT, if on { "true" } else { "false" });
            STATE.with_borrow(|state| {
               if let Some(alert) = &state.alert {
                  alert.set_checked(on);
               }
            });
         },
         (Hook::AlertDisable, UiEvent::Press) => {
            set_auto_translate(false);
            STATE.with_borrow_mut(|state| state.alert = None);
         },
         (tag, UiEvent::Input(language)) => {
            if let Some(setting) = LanguageSetting::ALL
               .into_iter()
               .find(|setting| setting.hook() == tag)
            {
               setting.save(&language);
            }
         },
         _ => {},
      }
   }

   fn action_visible(_tag: Hook, message: &Message) -> bool {
      !message_text(message).is_empty()
   }

   async fn message_action(tag: Hook, _child: Option<u32>, message: &Message) {
      let Some(id) = message.id() else {
         return;
      };
      let content = (tag == Hook::Row)
         .then(selected_text)
         .flatten()
         .unwrap_or_else(|| message_text(message));
      if content.is_empty() {
         return;
      }
      if let Some(translation) = service::translate(Direction::Received, &content).await {
         show_under(
            id,
            Some(Note {
               text: translation.text,
               from: translation.from,
            }),
         );
      }
   }

   fn message_clicked(_tag: Hook, message: &Message) -> bool {
      if clicked_on() != ClickSpot::Decoration {
         return false;
      }
      let Some(id) = message.id() else {
         return false;
      };
      let (noted, pieces) = STATE.with_borrow(|state| {
         let noted = state.notes.iter().any(|(key, _)| *key == id);
         (noted, state.pieces)
      });
      if !noted || (pieces && !dismiss_pressed()) {
         return false;
      }
      show_under(id, None);
      true
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      STATE.with_borrow(|state| {
         let (_, note) = state.notes.iter().find(|(key, _)| *key == id)?;
         let pieces = state.pieces.then(|| note.pieces()).flatten();
         Some(Rendered {
            pieces: pieces.unwrap_or_else(|| {
               vec![Piece {
                  text:  format!("{}\n(translated from {} - Dismiss)", note.text, note.from),
                  color: Some(MUTED),
                  icons: vec![],
               }]
            }),
            tint:   None,
         })
      })
   }
}
