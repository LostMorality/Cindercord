//! Port of Equicord's Quoter by Samwich, thororen, neoarz and prism.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/quoter

mod canvas;
mod dialog;
mod emoji;
mod font;
mod image;
mod send;

use std::{
   cell::RefCell,
   collections::HashMap,
};

use exports::sunbird::plugin::ui_handler::Event as UiEvent;
use sunbird::plugin::{
   entities::Message,
   json::Value,
   regex::{
      Pattern,
      PatternFlags,
   },
   stores::{
      Cell,
      sql,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Action,
      Choice,
      MessageAction,
      add_message_action,
   },
};

use crate::image::Quote;

const QUOTE: u32 = 0;
const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M21 3C21.5523 3 22 3.44772 22 4V18C22 18.5523 21.5523 19 21 19H6.455L2 22.5V4C2 3.44772 2.44772 3 3 3H21ZM20 5H4V18.385L5.76333 17H20V5ZM10.5153 7.4116L10.9616 8.1004C9.29402 9.0027 9.32317 10.4519 9.32317 10.7645C9.47827 10.7431 9.64107 10.7403 9.80236 10.7553C10.7045 10.8389 11.4156 11.5795 11.4156 12.5C11.4156 13.4665 10.6321 14.25 9.66558 14.25C9.12905 14.25 8.61598 14.0048 8.29171 13.6605C7.77658 13.1137 7.5 12.5 7.5 11.5052C7.5 9.75543 8.72825 8.18684 10.5153 7.4116ZM15.5153 7.4116L15.9616 8.1004C14.294 9.0027 14.3232 10.4519 14.3232 10.7645C14.4783 10.7431 14.6411 10.7403 14.8024 10.7553C15.7045 10.8389 16.4156 11.5795 16.4156 12.5C16.4156 13.4665 15.6321 14.25 14.6656 14.25C14.1291 14.25 13.616 14.0048 13.2917 13.6605C12.7766 13.1137 12.5 12.5 12.5 11.5052C12.5 9.75543 13.7283 8.18684 15.5153 7.4116Z"/></svg>"#;
const MENTION: &str = r"<@!?\d+>";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum QuoteFont {
   #[choice(value = "M PLUS Rounded 1c", label = "M PLUS Rounded 1c")]
   MPlusRounded,
   #[choice(value = "Open Sans", label = "Open Sans")]
   OpenSans,
   #[choice(value = "Momo Signature", label = "Momo Signature")]
   MomoSignature,
   #[choice(value = "Lora", label = "Lora")]
   Lora,
   #[choice(value = "Merriweather", label = "Merriweather")]
   Merriweather,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "quoteFont",
      title = "Quote Font",
      description = "Font for quote text (author/username always use M PLUS Rounded 1c)",
      default = QuoteFont::MPlusRounded
   )]
   quote_font: QuoteFont,
   #[setting(
      key = "watermark",
      title = "Watermark",
      description = "Custom watermark text (max 32 characters)",
      default = "Made with Equicord"
   )]
   watermark:  String,
}

thread_local! {
   static ROW: RefCell<Option<Action>> = const { RefCell::new(None) };
}

fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

async fn username(user: u64) -> Option<String> {
   let found = sql(
      "SELECT json_extract(CAST(v AS TEXT), '$.username') FROM users WHERE k = ? LIMIT 1"
         .to_owned(),
      vec![format!("{user:020}")],
   )
   .await
   .ok()?;
   match found.rows.first()?.first()? {
      Cell::Text(name) if !name.is_empty() => Some(name.clone()),
      _ => None,
   }
}

/// `content` with the names of the people it mentions.
async fn name_mentions(message: &Value, content: &str) -> String {
   let Ok(pattern) = Pattern::parse(MENTION, PatternFlags::GLOBAL) else {
      return content.to_owned();
   };
   let mut names = message
      .get("mentions")
      .map(|people| people.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|person| Some((person.get("id")?.unsigned()?, text(person, "username"))))
      .collect::<HashMap<_, _>>();
   let mut named = String::new();
   let mut from = 0;
   for found in pattern.find(content) {
      let (start, end) = (found.whole.start as usize, found.whole.end as usize);
      let user = content
         .get(start..end)
         .and_then(|mention| mention.trim_matches(['<', '@', '!', '>']).parse().ok());
      let (Some(user), Some(before)) = (user, content.get(from..start)) else {
         continue;
      };
      let name = match names.get(&user).cloned() {
         Some(name) => name,
         None => {
            let name = username(user).await;
            names.insert(user, name.clone());
            name
         },
      };
      if let Some(name) = name {
         named.push_str(before);
         named.push('@');
         named.push_str(&name);
         from = end;
      }
   }
   named.push_str(content.get(from..).unwrap_or_default());
   named
}

/// The picture of `author`, or the one Discord gives people without any.
fn avatar(author: &Value, id: u64) -> String {
   if let Some(hash) = text(author, "avatar") {
      return format!("https://cdn.discordapp.com/avatars/{id}/{hash}.png?size=512");
   }
   let pick = match author.get("discriminator").and_then(|old| old.unsigned()) {
      Some(old) if old > 0 => old % 5,
      _ => (id >> 22) % 6,
   };
   format!("https://cdn.discordapp.com/embed/avatars/{pick}.png")
}

async fn quote(message: &Value) -> Option<Quote> {
   let content = text(message, "content")?;
   let author = message.get("author")?;
   let username = text(&author, "username")?;
   Some(Quote {
      text: name_mentions(message, &content).await,
      name: text(&author, "global_name").unwrap_or_else(|| username.clone()),
      avatar: avatar(&author, author.get("id")?.unsigned()?),
      username,
      message: content,
   })
}

struct Quoter;

#[sunbird_sdk::plugin(
   settings: Options,
   platform: "desktop",
   grants: [discord_write, files, gateway, http],
   description: "Adds the ability to create an inspirational quote image from a message.",
   version: "1.0.1",
   author: "Samwich, thororen, neoarz, prism",
   min_sunbird: "2026.12.25.1200",
)]
impl Plugin for Quoter {
   async fn init() -> Result<(), String> {
      let row = add_message_action(QUOTE, &MessageAction {
         row:         Choice {
            label:  "Quote".to_owned(),
            icon:   Some(Icon::Svg(ICON.to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      })
      .map_err(|err| format!("no message menu: {}", err.name()))?;
      ROW.set(Some(row));
      Ok(())
   }

   fn action_visible(_tag: u32, message: &Message) -> bool {
      message.content().is_some_and(|content| !content.is_empty())
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      if let Some(quote) = quote(&message.json()).await {
         dialog::open(quote).await;
      }
   }

   async fn ui_event(tag: u32, event: UiEvent, _place: Place) {
      dialog::event(tag, event).await;
   }
}
