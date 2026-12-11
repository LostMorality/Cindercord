use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::now,
   http::{
      Method as HttpMethod,
      Request as HttpRequest,
      fetch,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   ui::{
      Action,
      Choice as UiChoice,
      Decorator,
      MessageAction,
      Piece,
      Rendered,
      add_message_action,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   Event,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "target",
      title = "Target language",
      description = "Language code to translate into, like en, de or ru",
      default = "en"
   )]
   target:        String,
   #[setting(
      key = "autoTranslate",
      title = "Auto translate",
      description = "Translate new messages in the channels below as they arrive",
      default = false
   )]
   auto_translate: bool,
   #[setting(
      key = "channels",
      title = "Channels",
      description = "Channel IDs to auto translate, separated by commas",
      default = ""
   )]
   channels:      String,
}

const API: &str = "https://translate.yandex.net/api/v1/tr.json/";
const MAX_NOTES: usize = 512;

thread_local! {
   static NOTES: RefCell<Vec<(u64, String)>> = const { RefCell::new(Vec::new()) };
   static NAMES: RefCell<Option<HashMap<String, String>>> = const { RefCell::new(None) };
   static UCID: RefCell<Option<String>> = const { RefCell::new(None) };
   static DECORATOR: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static HOOK: RefCell<Option<Subscription>> = const { RefCell::new(None) };
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
   static MARKUP: RefCell<bool> = const { RefCell::new(false) };
}

/// Yandex wants a client id per install; any 32 hex digits do, so it is
/// derived from the clock once per session.
fn ucid() -> String {
   UCID.with_borrow_mut(|slot| {
      slot
         .get_or_insert_with(|| {
            let mut state = now() ^ 0x9E37_79B9_7F4A_7C15;
            let mut out = String::with_capacity(32);
            for _ in 0..2 {
               state ^= state << 13;
               state ^= state >> 7;
               state ^= state << 17;
               out.push_str(&format!("{state:016x}"));
            }
            out
         })
         .clone()
   })
}

/// Google-style codes the settings may hold, in Yandex's spelling.
fn to_yandex(code: &str) -> String {
   match code {
      "zh-CN" | "zh-cn" => "zh".to_owned(),
      "iw" => "he".to_owned(),
      "jw" => "jv".to_owned(),
      other => other.to_ascii_lowercase(),
   }
}

fn url_encode(value: &str) -> String {
   let mut out = String::with_capacity(value.len());
   for byte in value.as_bytes() {
      match *byte {
         b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
            out.push(*byte as char)
         },
         _ => out.push_str(&format!("%{byte:02X}")),
      }
   }
   out
}

fn escape_html(text: &str) -> String {
   text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn unescape_html(text: &str) -> String {
   text
      .replace("&lt;", "<")
      .replace("&gt;", ">")
      .replace("&quot;", "\"")
      .replace("&#39;", "'")
      .replace("&amp;", "&")
}

/// Where a run Yandex must not touch ends: code, Discord tokens like
/// mentions, emojis and timestamps, and links.
fn kept_end(text: &str, at: usize) -> Option<usize> {
   let rest = &text[at..];
   if let Some(after) = rest.strip_prefix("```") {
      return after.find("```").map(|end| at + 3 + end + 3);
   }
   if let Some(after) = rest.strip_prefix('`') {
      return after
         .find(['`', '\n'])
         .filter(|end| after[*end..].starts_with('`') && *end > 0)
         .map(|end| at + 1 + end + 1);
   }
   if let Some(after) = rest.strip_prefix('<') {
      let end = after.find('>')?;
      let inner = &after[..end];
      let token = !inner.is_empty()
         && inner.len() <= 120
         && !inner.contains('\n')
         && (inner.starts_with('@')
            || inner.starts_with('#')
            || inner.starts_with(':')
            || inner.starts_with("a:")
            || inner.starts_with("t:")
            || inner.starts_with('/')
            || inner.starts_with("http"));
      return token.then_some(at + 1 + end + 1);
   }
   if rest.starts_with("https://") || rest.starts_with("http://") {
      let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
      return Some(at + end);
   }
   None
}

fn to_html(text: &str) -> (String, Vec<String>) {
   let mut kept = Vec::new();
   let mut html = String::with_capacity(text.len() + 16);
   let mut plain_from = 0;
   let mut at = 0;
   while at < text.len() {
      if let Some(end) = kept_end(text, at) {
         html.push_str(&escape_html(&text[plain_from..at]));
         html.push_str(&format!("<var>{}</var>", kept.len()));
         kept.push(text[at..end].to_owned());
         at = end;
         plain_from = end;
         continue;
      }
      at += text[at..].chars().next().map_or(1, char::len_utf8);
   }
   html.push_str(&escape_html(&text[plain_from..]));
   (html, kept)
}

fn from_html(html: &str, kept: &[String]) -> String {
   let mut out = String::with_capacity(html.len());
   let mut rest = html;
   while let Some(start) = rest.find("<var>") {
      let Some(close) = rest[start..].find("</var>") else {
         break;
      };
      out.push_str(&unescape_html(&rest[..start]));
      let index = rest[start + 5..start + close].trim().parse::<usize>().ok();
      if let Some(token) = index.and_then(|index| kept.get(index)) {
         out.push_str(token);
      }
      rest = &rest[start + close + 6..];
   }
   out.push_str(&unescape_html(rest));
   out
}

async fn language_names() -> HashMap<String, String> {
   if let Some(map) = NAMES.with_borrow(Clone::clone) {
      return map;
   }
   let response = fetch(HttpRequest {
      method:  HttpMethod::Get,
      url:     format!("{API}getLangs?ucid={}&srv=android&ui=en", ucid()),
      headers: vec![],
      body:    None,
   })
   .await;
   let map = response
      .ok()
      .filter(|response| response.status == 200)
      .and_then(|response| Value::parse(&String::from_utf8_lossy(&response.body)))
      .and_then(|body| body.get("langs"))
      .map(|langs| {
         langs
            .entries()
            .into_iter()
            .filter_map(|(code, name)| Some((code, name.text()?)))
            .collect::<HashMap<_, _>>()
      })
      .unwrap_or_default();
   if !map.is_empty() {
      NAMES.with_borrow_mut(|slot| *slot = Some(map.clone()));
   }
   map
}

async fn language_name(code: &str) -> String {
   language_names()
      .await
      .get(code)
      .cloned()
      .unwrap_or_else(|| code.to_owned())
}

struct Translation {
   text: String,
   from: String,
}

async fn yandex(text: &str, target: &str) -> Result<Translation, String> {
   let (html, kept) = to_html(text);
   let body = format!("text={}&lang={}", url_encode(&html), url_encode(target));
   let response = fetch(HttpRequest {
      method:  HttpMethod::Post,
      url:     format!("{API}translate?ucid={}&srv=android&format=html", ucid()),
      headers: vec![(
         "Content-Type".to_owned(),
         "application/x-www-form-urlencoded".to_owned(),
      )],
      body:    Some(body.into_bytes()),
   })
   .await
   .map_err(|err| format!("couldn't reach Yandex Translate ({err:?})"))?;
   let Some(parsed) = Value::parse(&String::from_utf8_lossy(&response.body)) else {
      return Err(format!("Yandex Translate answered HTTP {}", response.status));
   };
   let code = parsed.get("code").and_then(|code| code.integer()).unwrap_or(0);
   if code == 501 {
      return Err(format!(
         "Yandex Translate can't translate into \"{target}\", change the target language"
      ));
   }
   if code != 200 {
      let message = parsed
         .get("message")
         .and_then(|message| message.text())
         .unwrap_or_default();
      return Err(format!("Yandex Translate failed ({code}) {message}").trim_end().to_owned());
   }
   let translated = parsed
      .get("text")
      .map(|lines| {
         lines
            .items()
            .into_iter()
            .filter_map(|line| line.text())
            .collect::<Vec<_>>()
            .join("\n")
      })
      .unwrap_or_default();
   let from = parsed
      .get("lang")
      .and_then(|lang| lang.text())
      .and_then(|lang| lang.split('-').next().map(str::to_owned))
      .unwrap_or_default();
   Ok(Translation {
      text: from_html(&translated, &kept),
      from,
   })
}

/// Keeps host-side text from turning into markup in the markup decoration.
fn plain(text: &str) -> String {
   if !MARKUP.with_borrow(|markup| *markup) {
      return text.to_owned();
   }
   let mut out = String::with_capacity(text.len());
   for c in text.chars() {
      if matches!(c, '\\' | '*' | '_' | '~' | '|' | '`' | '<' | '>' | ':' | '#' | '@' | '[' | ']') {
         out.push('\\');
      }
      out.push(c);
   }
   out
}

fn show_under(id: u64, text: String) {
   NOTES.with_borrow_mut(|notes| {
      notes.retain(|(key, _)| *key != id);
      notes.push((id, text));
      if notes.len() > MAX_NOTES {
         notes.remove(0);
      }
   });
   DECORATOR.with_borrow(|slot| {
      if let Some(decorator) = slot.as_ref() {
         decorator.invalidate(Some(id));
      }
   });
}

async fn translate_message(id: u64, content: &str, quiet: bool) {
   let content = content.trim();
   if content.is_empty() {
      return;
   }
   let options = Options::load();
   let target = to_yandex(options.target.trim());
   let target = if target.is_empty() { "en".to_owned() } else { target };
   let translation = match yandex(content, &target).await {
      Ok(translation) => translation,
      Err(err) => {
         if quiet {
            write(Level::Warn, &format!("translating {id}: {err}"));
         } else {
            show_under(id, format!("Translation failed: {}", plain(&err)));
         }
         return;
      },
   };
   if translation.from == target || translation.text.trim() == content {
      if !quiet {
         let name = language_name(&target).await;
         show_under(id, format!("Already in {name}"));
      }
      return;
   }
   let name = language_name(&translation.from).await;
   show_under(id, format!("{} ({name})", translation.text.trim()));
}

struct YandexTranslate;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [gateway, http],
   description: "Translates messages with Yandex Translate, free and without an API key",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for YandexTranslate {
   async fn init() -> Result<(), String> {
      let subscription = subscribe(0, Event::MessageCreate.name(), Filter {
         channel: None,
         guild:   None,
         author:  None,
      })?;
      let (decorator, markup) = match decorate(0, Decoration::MessageContentMarkup.name(), 0) {
         Ok(decorator) => (decorator, true),
         Err(_) => (decorate(0, Decoration::MessageContent.name(), 0)?, false),
      };
      MARKUP.set(markup);
      let action = add_message_action(0, &MessageAction {
         row:         UiChoice {
            label:  "Yandex Translate".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    vec![],
      })?;
      DECORATOR.set(Some(decorator));
      HOOK.set(Some(subscription));
      ACTION.set(Some(action));
      Ok(())
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let options = Options::load();
      if !options.auto_translate {
         return;
      }
      let Some(message) = payload.message() else {
         return;
      };
      let (Some(id), Some(channel)) = (message.id(), message.channel()) else {
         return;
      };
      let listed = options
         .channels
         .split(',')
         .filter_map(|part| part.trim().parse::<u64>().ok())
         .any(|listed| listed == channel);
      if listed {
         let content = message.content().unwrap_or_default();
         translate_message(id, &content, true).await;
      }
   }

   fn action_visible(_tag: u32, message: &sunbird::plugin::entities::Message) -> bool {
      message
         .content()
         .is_some_and(|content| !content.trim().is_empty())
   }

   async fn message_action(
      _tag: u32,
      _child: Option<u32>,
      message: &sunbird::plugin::entities::Message,
   ) {
      let Some(id) = message.id() else {
         return;
      };
      let content = message.content().unwrap_or_default();
      translate_message(id, &content, false).await;
   }

   fn render(_tag: u32, id: u64) -> Option<Rendered> {
      NOTES.with_borrow(|notes| {
         notes.iter().find(|(key, _)| *key == id).map(|(_, text)| {
            Rendered {
               pieces: vec![Piece {
                  text:  text.clone(),
                  color: None,
                  icons: vec![],
               }],
               tint:   None,
            }
         })
      })
   }
}
