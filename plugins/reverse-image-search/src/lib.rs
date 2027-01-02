use std::cell::RefCell;

use sunbird::plugin::{
   entities::Message,
   http::open_url,
   json::Value,
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      listen,
   },
   types::Icon,
   ui::{
      Choice,
      MenuSide,
      MessageAction,
      UiError,
      add_message_action,
      choose,
   },
};
use sunbird_sdk::{
   MenuRow,
   MenusKind,
   Surface,
};

const LABEL: &str = "Search Image";
/// The row's id on the `menus` surface, and what its children's start with.
const ROW: &str = "search-image";
const ALL: &str = "All";
const TAG_ROWS: u32 = 1;
const TAG_PRESSED: u32 = 2;

static ENGINES: [(&str, &str); 7] = [
   ("Google", "https://lens.google.com/uploadbyurl?url="),
   ("Yandex", "https://yandex.com/images/search?rpt=imageview&url="),
   ("SauceNAO", "https://saucenao.com/search.php?url="),
   ("IQDB", "https://iqdb.org/?url="),
   ("Bing", "https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:"),
   ("TinEye", "https://www.tineye.com/search?url="),
   ("ImgOps", "https://imgops.com/start?url="),
];

struct Image {
   label: String,
   url:   String,
}

fn is_image_ext(filename: &str) -> bool {
   let lower = filename.to_ascii_lowercase();
   let Some(dot) = lower.rfind('.') else {
      return false;
   };
   let rest = &lower[dot + 1..];
   let rest = rest.split(['?', '#']).next().unwrap_or(rest);
   matches!(rest, "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "avif")
}

fn images(message: &Message) -> Vec<Image> {
   let mut found = Vec::new();
   for attachment in message.attachments() {
      let content_type = attachment.content_type().unwrap_or_default();
      let filename = attachment.filename().unwrap_or_default();
      if !content_type.starts_with("image/") && !is_image_ext(&filename) {
         continue;
      }
      let Some(url) = attachment.url() else {
         continue;
      };
      found.push(Image {
         label: filename,
         url,
      });
   }
   for embed in message.embeds() {
      let media = embed.image().or_else(|| embed.thumbnail());
      let Some(media) = media else {
         continue;
      };
      let Some(url) = media.url() else {
         continue;
      };
      let label = embed.title().unwrap_or_else(|| {
         url.rsplit('/').next().unwrap_or("Embed image").to_owned()
      });
      found.push(Image { label, url });
   }
   found
}

fn open(url: &str) {
   if let Err(err) = open_url(url) {
      write(Level::Warn, &format!("reverse-image-search: {err:?}"));
   }
}

async fn pick_image(list: &[Image]) -> Option<u32> {
   if list.len() < 2 {
      return Some(0);
   }
   let options = list
      .iter()
      .map(|image| Choice {
         label: image.label.clone(),
         icon:  None,
         danger: false,
      })
      .collect::<Vec<_>>();
   choose(Some("Which image?".to_owned()), None, options).await
}

/// Searches for the picture at `url` with the engine at `engine`, or with every
/// one for the All row after them.
fn search(url: &str, engine: usize) {
   let url = encode(url);
   let engines = ENGINES
      .get(engine)
      .map_or(&ENGINES[..], std::slice::from_ref);
   for (_, base) in engines {
      open(&format!("{base}{url}"));
   }
}

/// The engines and All, as the message action's submenu.
fn choices() -> Vec<Choice> {
   ENGINES
      .iter()
      .map(|(label, _)| {
         Choice {
            label:  (*label).to_owned(),
            icon:   None,
            danger: false,
         }
      })
      .chain([Choice {
         label:  ALL.to_owned(),
         icon:   Some(Icon::Mana("LinkExternalMedium".to_owned())),
         danger: false,
      }])
      .collect()
}

/// The picture the menu in `payload` opened on. Where the host doesn't tell
/// its address, that is the message's file when it has just one.
fn picture(payload: &Value) -> Option<String> {
   let context = payload.get("context")?;
   if let Some(src) = context
      .get("src")
      .and_then(|src| src.text())
      .filter(|src| !src.is_empty())
   {
      return Some(src);
   }
   let files = context.get("message")?.get("attachments")?.items();
   let [file] = &files[..] else {
      return None;
   };
   file.get("url")?.text()
}

/// The row on a picture, with its submenu.
fn rows() -> String {
   let children = ENGINES
      .iter()
      .map(|(label, base)| {
         format!(
            r#"{{"id":"{ROW}-{label}","label":"{label}","icon":"https://icons.duckduckgo.com/ip3/{}.ico"}}"#,
            host(base)
         )
      })
      .collect::<Vec<_>>()
      .join(",");
   format!(
      r#"[{{"id":"{ROW}","label":"{LABEL}","icon":"MagnifyingGlass","group":["copy-link","copy-native-link"],"children":[{children},{{"id":"{ROW}-all","label":"{ALL}","icon":"LinkExternalMedium"}}]}}]"#
   )
}

/// The host in the address `base`.
fn host(base: &str) -> &str {
   base.split('/').nth(2).unwrap_or(base)
}

/// Listens for the menu on a picture, `None` where the host has no such menu.
fn listen_menu() -> Option<Vec<Listener>> {
   [
      (TAG_ROWS, MenusKind::Rows),
      (TAG_PRESSED, MenusKind::Pressed),
   ]
   .into_iter()
   .map(|(tag, kind)| {
      listen(
         tag,
         Surface::Menus.name(),
         kind.name(),
         r#"{"target":"image"}"#,
      )
      .inspect_err(|err| {
         write(
            Level::Info,
            &format!("reverse-image-search: no picture menu: {}", err.name()),
         );
      })
      .ok()
   })
   .collect()
}

/// Percent-encodes `url` as `encodeURIComponent` does.
fn encode(url: &str) -> String {
   let mut out = String::with_capacity(url.len());
   for byte in url.bytes() {
      match byte {
         b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'!'
         | b'*' | b'\'' | b'(' | b')' => out.push(byte as char),
         _ => out.push_str(&format!("%{byte:02X}")),
      }
   }
   out
}

thread_local! {
   static ACTION: RefCell<Option<sunbird::plugin::ui::Action>> = const { RefCell::new(None) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

struct ReverseImageSearch;

#[sunbird_sdk::plugin(
   grants: [http, surfaces],
   description: "Adds ImageSearch to image context menus",
   version: "1.0.4",
   min_sunbird: "2027.01.02.0130",
   author: "Lil Poop",
)]
impl Plugin for ReverseImageSearch {
   async fn init() -> Result<(), String> {
      if let Some(listeners) = listen_menu() {
         LISTENERS.set(listeners);
         return Ok(());
      }
      let action = MessageAction {
         row: Choice {
            label:  LABEL.to_owned(),
            icon:   Some(Icon::Mana("MagnifyingGlass".to_owned())),
            danger: false,
         },
         priority:   0,
         conditional: true,
         children: choices(),
      };
      match add_message_action(0, &action) {
         Ok(handle) => {
            // Phones have one place for it.
            if let Err(err) = handle.place(MenuSide::With, MenuRow::CopyLink.name())
               && err != UiError::NotOnThisPlatform
            {
               write(
                  Level::Warn,
                  &format!("reverse-image-search: the row stays last: {}", err.name()),
               );
            }
            ACTION.set(Some(handle));
         },
         Err(err) => write(Level::Info, &format!("reverse-image-search: no message action: {}", err.name())),
      }
      Ok(())
   }

   fn action_visible(_tag: u32, message: &Message) -> bool {
      !images(message).is_empty()
   }

   async fn message_action(_tag: u32, child: Option<u32>, message: &Message) {
      let list = images(message);
      let Some(image) = pick_image(&list)
         .await
         .and_then(|index| list.get(index as usize))
      else {
         return;
      };
      // Phones show the row without its submenu.
      let engine = match child {
         Some(engine) => Some(engine),
         None => choose(Some("Search with".to_owned()), None, choices()).await,
      };
      if let Some(engine) = engine {
         search(&image.url, engine as usize);
      }
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      picture(&Value::parse(&payload)?).map(|_| rows())
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let Some(pressed) = Value::parse(&payload) else {
         return;
      };
      if pressed.get("id").and_then(|id| id.text()).as_deref() != Some(ROW) {
         return;
      }
      let Some(child) = pressed.get("child").and_then(|child| child.text()) else {
         return;
      };
      let engine = ENGINES
         .iter()
         .position(|(label, _)| child == format!("{ROW}-{label}"))
         .unwrap_or(ENGINES.len());
      if let Some(url) = picture(&pressed) {
         search(&url, engine);
      }
   }
}
