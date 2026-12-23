//! Equicord's OfficialCustomTypingIndicator: set Discord's own Nitro typing
//! style (three emoji, an animation and a word) from desktop.
//!
//! Discord only keeps the style when the save says it comes from the phone
//! app, so the save swaps the request headers for the Android app's through
//! the `presence` surface's `set-super-properties`, and puts them back after.
//! Discord's typing bar draws other people's styles itself; with `showOthers`
//! off the plugin holds the host's `plain-typing-dots` tweak, which makes the
//! bar draw the plain dots and "is typing" for everyone.

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::{
   gateway_send_handler::Verdict as FrameVerdict,
   ui_handler::Event,
};
use sunbird::plugin::{
   discord::get,
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   gateway_send::{
      SendHook,
      intercept,
   },
   host::now,
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      Kind,
      Spec,
      SwitchSpec,
      define,
   },
   surfaces::call,
   tweaks::{
      Held,
      take,
   },
   types::Place,
   ui::{
      Align,
      Button,
      ButtonStyle,
      Component,
      Image,
      Input,
      InputStyle,
      Mounted,
      Node,
      Select,
      SelectEntry,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      open_page,
      toast,
   },
};
use sunbird_sdk::{
   PresenceOp,
   Surface,
   Tweak,
};

const PRESENCE_OP: u32 = 3;
const EDIT_KEY: &str = "editor";
const TAG_PAGE: u32 = 0;
const TAG_ANIMATION: u32 = 1;
const TAG_WORD: u32 = 2;
const TAG_APPLY: u32 = 3;
const TAG_SURPRISE: u32 = 4;
const TAG_RESET: u32 = 5;
const TAG_REMOVE: u32 = 6;
const TAG_FRAME: u32 = 7;
const TAG_SLOT: u32 = 10;

const ANIMATIONS: [&str; 4] = ["None", "Pulse", "Ring", "Wave"];
const WORDS: [&str; 13] = [
   "typing",
   "yapping",
   "venting",
   "oversharing",
   "barking",
   "babbling",
   "daydreaming",
   "meowing",
   "purring",
   "chirping",
   "keysmashing",
   "thinking",
   "squeaking",
];
const ANNOUNCED_WORDS: [usize; 7] = [1, 2, 3, 4, 5, 6, 7];
const SURPRISE_POOL: [&str; 24] = [
   "😀", "😂", "🥹", "😎", "🤔", "😴", "🙃", "😈", "👀", "🔥", "✨", "💀", "🎉", "💖", "⭐", "🌙",
   "🐱", "🐶", "🦊", "🐸", "🍕", "☕", "🎮", "🎧",
];

const SAVED: &str = "Saved. Others see it while you type.";
const REMOVED: &str = "Removed. You're back to the normal typing dots.";
const NOT_REMOVED: &str =
   "Discord didn't remove it. Your style is still on your account, so try again later.";
const NEEDS_NITRO: &str = "Discord didn't save it. This needs full Nitro (not Nitro Basic).";
const NOT_SAVED: &str = "Discord didn't save it. Your account may not have this yet, or the \
                         plugin needs a newer app version.";
const MOBILE_VERSION: &str = "353.11";
const MOBILE_BUILD: u64 = 353_011;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "showOthers",
      title = "Show Others",
      description = "Show other people's custom typing styles. Off shows the plain dots \
                     everywhere, also where Discord draws styles itself.",
      default = true
   )]
   show_others: bool,
}

thread_local! {
   static PLAIN: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// Holds the plain dots tweak while `show_others` is off, logging why when it
/// is missing.
fn sync_plain(show_others: bool) {
   let held = if show_others {
      None
   } else {
      take(Tweak::PlainTypingDots.name())
         .inspect_err(|err| {
            write(
               Level::Warn,
               &format!("Typing styles still show here: {}", err.name()),
            );
         })
         .ok()
   };
   // The new hold is counted before the old one is dropped, so the patch
   // stays in while `show_others` stays off.
   PLAIN.with_borrow_mut(|plain| *plain = held);
}

fn define_settings() {
   define(&[
      Spec {
         key:         "showOthers".to_owned(),
         title:       "Show Others".to_owned(),
         description: Some(
            "Show other people's custom typing styles. Off shows the plain dots everywhere, also \
             where Discord draws styles itself."
               .to_owned(),
         ),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      },
      Spec {
         key:         EDIT_KEY.to_owned(),
         title:       "Edit your typing style".to_owned(),
         description: Some("Three emoji, an animation and a word, as the phone app sets them".to_owned()),
         kind:        Kind::Button(None),
      },
   ]);
}

#[derive(Clone, PartialEq, Eq)]
enum Emoji {
   Custom(String, bool),
   Unicode(String),
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Style {
   emojis:    Vec<Emoji>,
   animation: usize,
   word:      usize,
}

impl Style {
   fn from_server(value: Option<Value>) -> Option<Self> {
      let value = value.filter(|value| value.to_text() != "null")?;
      let emojis = value
         .get("emojis")
         .map(|list| list.items())
         .unwrap_or_default()
         .into_iter()
         .filter_map(|emoji| {
            if let Some(id) = emoji.get("custom_emoji_id").and_then(|id| id.text()) {
               let animated = emoji.get("animated").and_then(|a| a.boolean()).unwrap_or(false);
               Some(Emoji::Custom(id, animated))
            } else {
               emoji.get("unicode_emoji").and_then(|name| name.text()).map(Emoji::Unicode)
            }
         })
         .collect::<Vec<_>>();
      let index = |key: &str, len: usize| {
         value
            .get(key)
            .and_then(|v| v.unsigned())
            .and_then(|v| usize::try_from(v).ok())
            .filter(|v| *v < len)
            .unwrap_or(0)
      };
      let style = Self {
         emojis,
         animation: index("animation", ANIMATIONS.len()),
         word: index("typing_suggestion", WORDS.len()),
      };
      (!style.emojis.is_empty() || style.animation != 0 || style.word != 0).then_some(style)
   }

   fn to_server(&self) -> String {
      let emojis = self
         .emojis
         .iter()
         .map(|emoji| {
            match emoji {
               Emoji::Custom(id, _) => format!("{{\"custom_emoji_id\":{}}}", id.to_json()),
               Emoji::Unicode(name) => format!("{{\"unicode_emoji\":{}}}", name.to_json()),
            }
         })
         .collect::<Vec<_>>();
      format!(
         "{{\"emojis\":[{}],\"animation\":{},\"typing_suggestion\":{}}}",
         emojis.join(","),
         self.animation,
         self.word
      )
   }
}

/// Reads what was typed into a slot: an emoji, `<:name:id>`, `<a:name:id>`
/// or a custom emoji's ID.
fn parse_emoji(text: &str) -> Option<Emoji> {
   let text = text.trim();
   if text.is_empty() {
      return None;
   }
   if text.bytes().all(|b| b.is_ascii_digit()) && (16..=21).contains(&text.len()) {
      return Some(Emoji::Custom(text.to_owned(), false));
   }
   if let Some(inner) = text.strip_prefix('<').and_then(|t| t.strip_suffix('>')) {
      let animated = inner.starts_with("a:");
      let id = inner.rsplit(':').next()?;
      return (id.bytes().all(|b| b.is_ascii_digit()) && !id.is_empty())
         .then(|| Emoji::Custom(id.to_owned(), animated));
   }
   let plain = text.chars().any(|c| c.is_ascii_alphanumeric() || c.is_whitespace());
   (!plain && text.chars().count() <= 16).then(|| Emoji::Unicode(text.to_owned()))
}

fn emoji_text(emoji: &Emoji) -> String {
   match emoji {
      Emoji::Custom(id, true) => format!("<a:emoji:{id}>"),
      Emoji::Custom(id, false) => format!("<:emoji:{id}>"),
      Emoji::Unicode(name) => name.clone(),
   }
}

#[derive(Default)]
struct Page {
   _mounted:  Option<Mounted>,
   slots:     Vec<Node>,
   animation: Option<Node>,
   word:      Option<Node>,
   preview:   Option<Node>,
   parts:     Vec<Node>,
   status:    Option<Node>,
}

#[derive(Default)]
struct State {
   frames: Option<SendHook>,
   page:   Option<Page>,
   saved:  Option<Style>,
   draft:  Style,
   slots:  [String; 3],
   name:   String,
   nitro:  bool,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static SAVING: Cell<bool> = const { Cell::new(false) };
}

fn uuid(seed: u64) -> String {
   let mut x = seed ^ 0x9E37_79B9_7F4A_7C15;
   let mut next = || {
      x ^= x << 13;
      x ^= x >> 7;
      x ^= x << 17;
      x
   };
   let (a, b) = (next(), next());
   format!(
      "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
      (a >> 32) as u32,
      (a >> 16) as u16,
      a as u16 & 0x0FFF,
      ((b >> 48) as u16 & 0x3FFF) | 0x8000,
      b & 0xFFFF_FFFF_FFFF
   )
}

fn mobile_properties() -> String {
   let seed = now();
   format!(
      "{{\"os\":\"Android\",\"browser\":\"Discord Android\",\"device\":\"panther\",\
       \"system_locale\":\"en-US\",\"has_client_mods\":false,\"client_version\":\"{MOBILE_VERSION} \
       - rn\",\"release_channel\":\"googleRelease\",\"device_vendor_id\":\"{}\",\"design_id\":2,\
       \"browser_user_agent\":\"\",\"browser_version\":\"\",\"os_version\":\"34\",\
       \"os_sdk_version\":\"34\",\"client_build_number\":{MOBILE_BUILD},\
       \"client_event_source\":null,\"client_launch_id\":\"{}\",\
       \"client_heartbeat_session_id\":\"{}\"}}",
      uuid(seed),
      uuid(seed.rotate_left(17)),
      uuid(seed.rotate_left(41)),
   )
}

fn set_headers(properties: &str) -> Result<(), String> {
   match call(
      Surface::Presence.name(),
      PresenceOp::SetSuperProperties.name(),
      &format!("{{\"properties\":{properties}}}"),
   ) {
      Ok(_) => Ok(()),
      Err(UiError::NotFoundInThisBuild) => {
         Err("This Cindercord build can't send the phone app's headers yet, which Discord needs \
              to save a typing style."
            .to_owned())
      },
      Err(err) => Err(format!("Couldn't switch the request headers: {}", err.name())),
   }
}

fn first_field_error(errors: &Value) -> Option<String> {
   if let Some(message) = errors
      .get("_errors")
      .and_then(|list| list.items().into_iter().next())
      .and_then(|first| first.get("message"))
      .and_then(|message| message.text())
   {
      return Some(message);
   }
   errors
      .entries()
      .into_iter()
      .filter(|(key, _)| key != "_errors")
      .find_map(|(_, value)| first_field_error(&value))
}

fn error_text(body: &str) -> String {
   let Some(value) = Value::parse(body) else {
      return "Discord refused the change.".to_owned();
   };
   if value.get("captcha_key").is_some() {
      return "Discord asked for a captcha and it wasn't finished. Try again and solve it."
         .to_owned();
   }
   value
      .get("errors")
      .and_then(|errors| first_field_error(&errors))
      .or_else(|| value.get("message").and_then(|m| m.text()))
      .unwrap_or_else(|| "Discord refused the change.".to_owned())
}

/// Saves `style` (None removes it) and says whether Discord kept it.
async fn save(style: Option<&Style>) -> Result<bool, String> {
   set_headers(&mobile_properties())?;
   let body = format!(
      "{{\"typing_indicator_style\":{}}}",
      style.map_or_else(|| "null".to_owned(), Style::to_server)
   );
   let response = send(Write {
      method: WriteMethod::Patch,
      path:   "/users/@me".to_owned(),
      body:   Some(body),
   })
   .await;
   let _ = set_headers("null");
   let response = response.map_err(|err| format!("Couldn't reach Discord: {err:?}"))?;
   if !(200..300).contains(&response.status) {
      return Err(error_text(&response.body));
   }
   let replied = Value::parse(&response.body);
   if Style::from_server(replied.as_ref().and_then(|me| me.get("typing_indicator_style"))).as_ref()
      == style
   {
      return Ok(true);
   }
   let me = get("/users/@me".to_owned())
      .await
      .ok()
      .filter(|response| response.status == 200)
      .and_then(|response| Value::parse(&response.body))
      .filter(|me| me.get("id").is_some())
      .ok_or(
         "Couldn't check with Discord whether it worked. Reopen the editor to see your current \
          style.",
      )?;
   Ok(Style::from_server(me.get("typing_indicator_style")).as_ref() == style)
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn text(value: &str, style: TextStyle) -> Component {
   Component::Text(Text {
      value: value.to_owned(),
      style,
      color: None,
   })
}

fn button(tag: u32, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(tag, &Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style,
      active: false,
      disabled: false,
   }))
}

fn choices(list: &[&str], selected: usize, word: bool) -> Select {
   Select {
      entries:  list
         .iter()
         .enumerate()
         .map(|(index, label)| {
            SelectEntry {
               value: index.to_string(),
               label: if word { format!("is {label}…") } else { (*label).to_owned() },
            }
         })
         .collect(),
      selected: Some(selected.to_string()),
   }
}

fn preview_text(state: &State) -> String {
   let animation = ANIMATIONS[state.draft.animation];
   format!("{} is {}…  ({animation})", state.name, WORDS[state.draft.word])
}

/// The preview's emoji, custom ones drawn as their pictures.
fn preview_parts(state: &State) -> Vec<Component> {
   if state.draft.emojis.len() != 3 {
      return vec![text("• • •", TextStyle::Body)];
   }
   state
      .draft
      .emojis
      .iter()
      .map(|emoji| {
         match emoji {
            Emoji::Custom(id, animated) => {
               Component::Image(Image {
                  url:    format!(
                     "https://cdn.discordapp.com/emojis/{id}.{}?size=48",
                     if *animated { "gif" } else { "webp" }
                  ),
                  width:  22,
                  height: 22,
               })
            },
            Emoji::Unicode(name) => text(name, TextStyle::Body),
         }
      })
      .collect()
}

fn set_status(value: &str) {
   STATE.with_borrow(|state| {
      if let Some(node) = state.page.as_ref().and_then(|page| page.status.as_ref()) {
         let _ = node.update(&text(value, TextStyle::Muted));
      }
   });
}

fn redraw() {
   STATE.with_borrow_mut(|state| {
      let mut components = preview_parts(state);
      components.push(text(&preview_text(state), TextStyle::Body));
      let Some(page) = state.page.as_mut() else {
         return;
      };
      let Some(row) = &page.preview else {
         return;
      };
      for part in page.parts.drain(..) {
         row.remove(&part);
      }
      for component in &components {
         if let Ok(part) = Node::create(TAG_PAGE, component) {
            row.insert(&part, None);
            page.parts.push(part);
         }
      }
   });
}

/// Puts the draft back into every box.
fn refill() {
   STATE.with_borrow_mut(|state| {
      let texts = [0, 1, 2].map(|i| state.draft.emojis.get(i).map(emoji_text).unwrap_or_default());
      state.slots = texts.clone();
      let Some(page) = &state.page else {
         return;
      };
      for (node, value) in page.slots.iter().zip(&texts) {
         node.set_input(value);
      }
      if let Some(node) = &page.animation {
         let _ = node.update_select(&choices(&ANIMATIONS, state.draft.animation, false));
      }
      if let Some(node) = &page.word {
         let _ = node.update_select(&choices(&WORDS, state.draft.word, true));
      }
   });
   redraw();
}

async fn open() -> Result<(), String> {
   let me = get("/users/@me".to_owned())
      .await
      .ok()
      .filter(|response| response.status == 200)
      .and_then(|response| Value::parse(&response.body))
      .ok_or("couldn't read your account")?;
   let saved = Style::from_server(me.get("typing_indicator_style"));
   let name = me
      .get("global_name")
      .and_then(|n| n.text())
      .or_else(|| me.get("username").and_then(|n| n.text()))
      .unwrap_or_else(|| "You".to_owned());
   let nitro = me.get("premium_type").and_then(|p| p.unsigned()) == Some(2);
   let ui = |err: UiError| err.name().to_owned();
   let root = Node::create(TAG_PAGE, &Component::Column(stack(Space::Md, Align::Stretch))).map_err(ui)?;
   if !nitro {
      root.insert(
         &Node::create(TAG_PAGE, &text(
            "Discord only saves this with full Nitro (not Nitro Basic). You can still try out \
             styles here.",
            TextStyle::Label,
         ))
         .map_err(ui)?,
         None,
      );
   }
   let preview = Node::create(TAG_PAGE, &Component::Row(stack(Space::Sm, Align::Center))).map_err(ui)?;
   root.insert(&preview, None);
   root.insert(
      &Node::create(TAG_PAGE, &text(
         "This is how others see you. You never see your own while typing.",
         TextStyle::Muted,
      ))
      .map_err(ui)?,
      None,
   );
   root.insert(&Node::create(TAG_PAGE, &text("Emoji", TextStyle::Label)).map_err(ui)?, None);
   let row = Node::create(TAG_PAGE, &Component::Row(stack(Space::Sm, Align::Center))).map_err(ui)?;
   let mut slots = Vec::with_capacity(3);
   for index in 0..3u32 {
      let slot = Node::create(TAG_SLOT + index, &Component::Input(Input {
         initial:     String::new(),
         placeholder: format!("Emoji {}", index + 1),
         style:       InputStyle::Plain,
         multiline:   false,
      }))
      .map_err(ui)?;
      row.insert(&slot, None);
      slots.push(slot);
   }
   root.insert(&row, None);
   root.insert(
      &Node::create(TAG_PAGE, &text(
         "Type an emoji, or paste a server emoji as <:name:id> or its ID. The first one fills \
          the empty slots.",
         TextStyle::Muted,
      ))
      .map_err(ui)?,
      None,
   );
   root.insert(&Node::create(TAG_PAGE, &text("Animation", TextStyle::Label)).map_err(ui)?, None);
   let animation = Node::create_select(TAG_ANIMATION, &choices(&ANIMATIONS, 0, false)).map_err(ui)?;
   root.insert(&animation, None);
   root.insert(&Node::create(TAG_PAGE, &text("Word", TextStyle::Label)).map_err(ui)?, None);
   let word = Node::create_select(TAG_WORD, &choices(&WORDS, 0, true)).map_err(ui)?;
   root.insert(&word, None);
   let buttons = Node::create(TAG_PAGE, &Component::Row(stack(Space::Sm, Align::Center))).map_err(ui)?;
   buttons.insert(&button(TAG_APPLY, "Apply", ButtonStyle::Primary).map_err(ui)?, None);
   buttons.insert(&button(TAG_SURPRISE, "Surprise me", ButtonStyle::Secondary).map_err(ui)?, None);
   buttons.insert(&button(TAG_RESET, "Reset", ButtonStyle::Secondary).map_err(ui)?, None);
   buttons.insert(&button(TAG_REMOVE, "Remove", ButtonStyle::Danger).map_err(ui)?, None);
   root.insert(&buttons, None);
   let status = Node::create(TAG_PAGE, &text("", TextStyle::Muted)).map_err(ui)?;
   root.insert(&status, None);
   let mounted = open_page("Custom Typing Indicator", &root).map_err(ui)?;
   STATE.with_borrow_mut(|state| {
      state.draft = saved.clone().unwrap_or_default();
      state.saved = saved;
      state.name = name;
      state.nitro = nitro;
      state.page = Some(Page {
         _mounted: Some(mounted),
         slots,
         animation: Some(animation),
         word: Some(word),
         preview: Some(preview),
         parts: Vec::new(),
         status: Some(status),
      });
   });
   refill();
   Ok(())
}

/// Rebuilds the draft's emoji from the slots, the first one filling the
/// empty slots like the phone app.
fn slot_input(index: usize, value: String) {
   STATE.with_borrow_mut(|state| {
      state.slots[index] = value;
      let parsed = state.slots.iter().map(|slot| parse_emoji(slot)).collect::<Vec<_>>();
      let fill = parsed[index].clone().or_else(|| parsed.iter().flatten().next().cloned());
      state.draft.emojis = match fill {
         Some(fill) => parsed.into_iter().map(|e| e.unwrap_or_else(|| fill.clone())).collect(),
         None => Vec::new(),
      };
   });
   set_status("");
   redraw();
}

async fn apply(style: Option<Style>) {
   if SAVING.replace(true) {
      set_status("A save is already running. Wait for it to finish.");
      return;
   }
   set_status(if style.is_some() { "Saving…" } else { "Removing…" });
   let result = save(style.as_ref()).await;
   SAVING.set(false);
   let nitro = STATE.with_borrow(|state| state.nitro);
   let message = match (&style, result) {
      (_, Err(err)) => err,
      (None, Ok(true)) => {
         STATE.with_borrow_mut(|state| {
            state.saved = None;
            state.draft = Style::default();
         });
         refill();
         REMOVED.to_owned()
      },
      (None, Ok(false)) => NOT_REMOVED.to_owned(),
      (Some(style), Ok(true)) => {
         STATE.with_borrow_mut(|state| state.saved = Some(style.clone()));
         SAVED.to_owned()
      },
      (Some(_), Ok(false)) => if nitro { NOT_SAVED } else { NEEDS_NITRO }.to_owned(),
   };
   set_status(&message);
}

struct OfficialCustomTypingIndicator;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [discord_write, gateway_send, surfaces],
   description: "Discord's own Nitro Custom Typing Indicator, now on desktop (Desktop)",
   version: "1.1.1",
   author: "Cindercord",
)]
impl Plugin for OfficialCustomTypingIndicator {
   async fn init() -> Result<(), String> {
      define_settings();
      // The presence surface asks for the frame hook's grant; op 3 frames pass
      // through untouched.
      let frames = intercept(TAG_FRAME, PRESENCE_OP)
         .map_err(|err| format!("can't reach the request headers: {err:?}"))?;
      STATE.with_borrow_mut(|state| state.frames = Some(frames));
      sync_plain(Options::load().show_others);
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      sync_plain(options.show_others);
   }

   async fn setting_pressed(key: String) {
      if key == EDIT_KEY
         && let Err(err) = open().await
      {
         toast(&format!("Custom Typing Indicator: {err}"));
      }
   }

   fn gateway_send(_tag: u32, _op: u32, _data: String) -> FrameVerdict {
      FrameVerdict::Keep
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_PAGE, Event::Dismissed) => STATE.with_borrow_mut(|state| state.page = None),
         (TAG_ANIMATION, Event::Input(value)) => {
            STATE.with_borrow_mut(|state| {
               state.draft.animation = value.parse().unwrap_or(0).min(ANIMATIONS.len() - 1);
            });
            redraw();
         },
         (TAG_WORD, Event::Input(value)) => {
            STATE.with_borrow_mut(|state| {
               state.draft.word = value.parse().unwrap_or(0).min(WORDS.len() - 1);
            });
            redraw();
         },
         (TAG_APPLY, Event::Press) => {
            let draft = STATE.with_borrow(|state| state.draft.clone());
            if draft.emojis.len() != 3 {
               set_status("Pick three emoji first.");
            } else if STATE.with_borrow(|state| state.saved.as_ref() == Some(&draft)) {
               set_status("That's already your style.");
            } else {
               apply(Some(draft)).await;
            }
         },
         (TAG_SURPRISE, Event::Press) => {
            let seed = now();
            let mut picked: Vec<Emoji> = Vec::with_capacity(3);
            let mut x = seed | 1;
            while picked.len() < 3 {
               x ^= x << 13;
               x ^= x >> 7;
               x ^= x << 17;
               let emoji = Emoji::Unicode(SURPRISE_POOL[(x % SURPRISE_POOL.len() as u64) as usize].to_owned());
               if !picked.contains(&emoji) {
                  picked.push(emoji);
               }
            }
            STATE.with_borrow_mut(|state| {
               state.draft = Style {
                  emojis:    picked,
                  animation: 1 + (x >> 8) as usize % (ANIMATIONS.len() - 1),
                  word:      ANNOUNCED_WORDS[(x >> 16) as usize % ANNOUNCED_WORDS.len()],
               };
            });
            refill();
            set_status("");
         },
         (TAG_RESET, Event::Press) => {
            STATE.with_borrow_mut(|state| state.draft = state.saved.clone().unwrap_or_default());
            refill();
            set_status("");
         },
         (TAG_REMOVE, Event::Press) => {
            if STATE.with_borrow(|state| state.saved.is_none()) {
               set_status("You have no style saved.");
            } else {
               apply(None).await;
            }
         },
         (tag, Event::Input(value) | Event::Submit(value)) if (TAG_SLOT..TAG_SLOT + 3).contains(&tag) => {
            slot_input((tag - TAG_SLOT) as usize, value);
         },
         _ => {},
      }
   }
}
