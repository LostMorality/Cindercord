//! Port of Vencord's CopyFileContents by Obsidian and Nuckyz.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/copyFileContents

use std::cell::RefCell;

use sunbird::plugin::{
   entities::Message,
   host::{
      defer,
      sleep,
   },
   http::{
      Method,
      Request,
      fetch,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      drawn_message,
      find_message,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   ui::{
      Decorator,
      Rendered,
      copy,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationsKind,
   NoticesOp,
   Pin,
   PinLayer,
   Surface,
   ToastKind,
   pin_ids,
   toast_args,
};

/// Discord's box under a text file's preview, and the one of its large view.
const FOOTERS: [&str; 2] = ["text-footer", "text-whole-footer"];
/// The box around one preview, whose name tells files on a message apart.
const PREVIEW: &str = "text-*";
/// The bytes of a file Discord loads for its preview.
const LOADED: u64 = 50_001;
const COPIED_MS: u32 = 2000;
/// Messages with text files remembered.
const MOST: usize = 500;
const LARGE: &str = "File too large to copy";

const COPY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M3 16a1 1 0 0 1-1-1v-5a8 8 0 0 1 8-8h5a1 1 0 0 1 1 1v.5a.5.5 0 0 1-.5.5H10a6 6 0 0 0-6 6v5.5a.5.5 0 0 1-.5.5H3Z"/><path d="M6 18a4 4 0 0 0 4 4h8a4 4 0 0 0 4-4v-4h-3a5 5 0 0 1-5-5V6h-4a4 4 0 0 0-4 4v8Z"/><path d="M21.73 12a3 3 0 0 0-.6-.88l-4.25-4.24a3 3 0 0 0-.88-.61V9a3 3 0 0 0 3 3h2.73Z"/></svg>"#;
const CHECK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M21.7 5.3a1 1 0 0 1 0 1.4l-12 12a1 1 0 0 1-1.4 0l-6-6a1 1 0 1 1 1.4-1.4L9 16.58l11.3-11.3a1 1 0 0 1 1.4 0Z"/></svg>"#;
const NO_ENTRY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm0 18c-4.42 0-8-3.58-8-8 0-1.85.63-3.55 1.69-4.9L16.9 18.31C15.55 19.37 13.85 20 12 20zm6.31-3.1L7.1 5.69C8.45 4.63 10.15 4 12 4c4.42 0 8 3.58 8 8 0 1.85-.63 3.55-1.69 4.9z"/></svg>"#;

/// Text files Discord may be told no type of.
const EXTENSIONS: [&str; 62] = [
   "ada", "asm", "bash", "bat", "c", "cc", "cfg", "cmd", "conf", "cpp", "cs", "css", "csv", "cxx",
   "diff", "ex", "exs", "go", "gradle", "h", "hpp", "hs", "html", "ini", "java", "js", "json",
   "jsx", "kt", "kts", "less", "log", "lua", "luau", "m", "md", "nim", "nix", "patch", "php", "pl",
   "ps1", "py", "r", "rb", "rs", "sass", "scala", "scss", "sh", "sql", "svg", "swift", "toml",
   "ts", "tsx", "txt", "vb", "vue", "xml", "yaml", "yml",
];

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Seen,
   Place,
   Copy,
   Still,
}

struct File {
   id:    Option<u64>,
   url:   String,
   size:  Option<u64>,
   text:  bool,
   media: bool,
}

impl File {
   fn large(&self) -> bool {
      self.size.is_some_and(|size| size > LOADED)
   }
}

/// A message with text files: how many, and whether all are too large.
struct Seen {
   message: u64,
   several: bool,
   large:   bool,
}

#[derive(Default)]
struct State {
   seen:    Vec<Seen>,
   /// The messages whose file was just copied, with the box pressed.
   copied:  Vec<(u64, Option<String>)>,
   /// The messages whose file is on its way.
   loading: Vec<u64>,
   /// The buttons there are, by what was asked for.
   pins:    Vec<(String, Listener)>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
   static SEEING: RefCell<Option<Decorator>> = const { RefCell::new(None) };
}

fn files_in(message: &Value) -> Vec<File> {
   let Some(files) = message.get("attachments") else {
      return Vec::new();
   };
   files
      .items()
      .into_iter()
      .filter_map(|file| {
         let words = |key: &str| file.get(key).and_then(|value| value.text());
         let kind = words("content_type")
            .unwrap_or_default()
            .to_ascii_lowercase();
         let kind = kind.split(';').next().unwrap_or_default().trim().to_owned();
         let extension = words("filename")
            .and_then(|name| Some(name.rsplit_once('.')?.1.to_ascii_lowercase()))
            .unwrap_or_default();
         let media = ["image/", "video/", "audio/"]
            .iter()
            .any(|start| kind.starts_with(start));
         Some(File {
            id: file.get("id").and_then(|id| id.unsigned()),
            url: words("url").or_else(|| words("proxy_url"))?,
            size: file.get("size").and_then(|size| size.unsigned()),
            text: !media
               && (kind.starts_with("text/")
                  || kind.ends_with("json")
                  || kind.ends_with("xml")
                  || kind.ends_with("javascript")
                  || EXTENSIONS.contains(&extension.as_str())),
            media,
         })
      })
      .collect()
}

/// The files of `message` and of what it forwards.
fn files_of(message: &Message) -> Vec<File> {
   let mut files = files_in(&message.json());
   for snapshot in message.snapshots() {
      files.extend(files_in(&snapshot.json()));
   }
   files
}

/// The file behind the preview named `names`, on a message with `files`.
fn chosen<'files>(files: &'files [File], names: &[String], message: u64) -> Option<&'files File> {
   let texts = files.iter().filter(|file| file.text).collect::<Vec<_>>();
   let numbers = names
      .iter()
      .flat_map(|name| name.split(|letter: char| !letter.is_ascii_digit()))
      .filter_map(|digits| digits.parse::<u64>().ok())
      .filter(|&number| number != message)
      .collect::<Vec<_>>();
   if let Some(file) = files
      .iter()
      .find(|file| file.id.is_some_and(|id| numbers.contains(&id)))
   {
      return Some(file);
   }
   if let [file] = texts[..] {
      return Some(file);
   }
   if let Some(file) = numbers
      .last()
      .and_then(|&at| files.get(usize::try_from(at).ok()?))
      .filter(|file| file.text)
   {
      return Some(file);
   }
   let mut others = files.iter().filter(|file| !file.media);
   match (others.next(), others.next()) {
      (Some(file), None) if texts.is_empty() => Some(file),
      _ => None,
   }
}

fn toast(text: &str, kind: ToastKind) {
   if let Err(err) = call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(text, kind),
   ) {
      write(Level::Info, &format!("no toast: {}", err.name()));
   }
}

fn pin(footer: &str, icon: &str, color: &str, tooltip: &str, more: &Pin<'_>) -> String {
   Pin {
      on: footer,
      size: Some(18.0),
      padding: [0.0, 8.0],
      icon: &[PinLayer {
         svg:   icon,
         color: Some(color),
      }],
      tooltip: Some(tooltip),
      press: true,
      ..*more
   }
   .json()
}

/// The buttons as they should be now, with what a press on each does.
fn wanted(state: &State) -> Vec<(Hook, String)> {
   const COLOR: &str = "interactive-icon-default";
   let copied = |id: u64| state.copied.iter().any(|(message, _)| *message == id);
   let some = |test: &dyn Fn(&Seen) -> bool| {
      state
         .seen
         .iter()
         .filter(|seen| test(seen))
         .map(|seen| seen.message)
         .collect::<Vec<_>>()
   };
   let large = some(&|seen| seen.large);
   let one = some(&|seen| !seen.large && !seen.several && !copied(seen.message));
   let several = some(&|seen| !seen.large && seen.several && !copied(seen.message));
   let mut taken = some(&|seen| seen.large || seen.several);
   taken.extend(state.copied.iter().map(|(message, _)| *message));

   let mut pins = Vec::new();
   for footer in FOOTERS {
      let add = |icon, tooltip, more: &Pin<'_>| pin(footer, icon, COLOR, tooltip, more);
      // The large view stands apart from its message, so it gets a button only
      // where it says which it is about.
      if footer == FOOTERS[0] {
         let more = Pin {
            without: &taken,
            ..Pin::default()
         };
         pins.push((Hook::Copy, add(COPY, "Copy File Contents", &more)));
      } else if !one.is_empty() {
         let more = Pin {
            ids: &one,
            ..Pin::default()
         };
         pins.push((Hook::Copy, add(COPY, "Copy File Contents", &more)));
      }
      if !several.is_empty() {
         let more = Pin {
            ids: &several,
            under: Some(PREVIEW),
            ..Pin::default()
         };
         pins.push((Hook::Copy, add(COPY, "Copy File Contents", &more)));
      }
      if !large.is_empty() {
         let more = Pin {
            ids: &large,
            ..Pin::default()
         };
         pins.push((
            Hook::Still,
            pin(footer, NO_ENTRY, "channel-icon", LARGE, &more),
         ));
      }
      for (message, preview) in &state.copied {
         let more = Pin {
            ids: &[*message],
            under: preview.as_deref(),
            ..Pin::default()
         };
         pins.push((Hook::Still, add(CHECK, "Copied!", &more)));
      }
   }
   pins
}

/// Puts the buttons where they should be now, leaving those that stay.
fn place() -> Result<(), String> {
   let wanted = STATE.with_borrow(wanted);
   let mut held = STATE.with_borrow_mut(|state| std::mem::take(&mut state.pins));
   let mut failed = None;
   let mut pins = Vec::with_capacity(wanted.len());
   for (hook, options) in wanted {
      if let Some(at) = held.iter().position(|(known, _)| *known == options) {
         pins.push(held.swap_remove(at));
         continue;
      }
      match listen(
         hook.into(),
         Surface::Decorations.name(),
         DecorationsKind::Pin.name(),
         &options,
      ) {
         Ok(listener) => pins.push((options, listener)),
         Err(err) => failed = Some(format!("no button on text files: {}", err.name())),
      }
   }
   STATE.with_borrow_mut(|state| state.pins = pins);
   drop(held);
   failed.map_or(Ok(()), Err)
}

fn replace() {
   if let Err(err) = place() {
      write(Level::Warn, &err);
   }
}

async fn contents(file: &File) -> Result<String, String> {
   let response = fetch(Request {
      method:  Method::Get,
      url:     file.url.clone(),
      headers: Vec::new(),
      body:    None,
   })
   .await
   .map_err(String::from)?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   let bytes = &response.body[..];
   let text = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
   Ok(String::from_utf8_lossy(text).into_owned())
}

struct CopyFileContents;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, http, surfaces],
   description: "Adds a button to text file attachments to copy their contents",
   version: "1.0.0",
   author: "Obsidian, Nuckyz",
   min_sunbird: "2026.12.26.0600",
   tags: Hook,
)]
impl Plugin for CopyFileContents {
   async fn init() -> Result<(), String> {
      place()?;
      match decorate(Hook::Seen.into(), Decoration::MessageMark.name(), 0) {
         Ok(seeing) => SEEING.set(Some(seeing)),
         Err(err) => {
            write(
               Level::Info,
               &format!("large files are only told on a press: {}", err.name()),
            );
         },
      }
      Ok(())
   }

   /// Draws nothing: it is how the messages on screen are known.
   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      let files = files_of(&drawn_message(id)?);
      let texts = files.iter().filter(|file| file.text).count();
      if texts == 0 {
         return None;
      }
      let new = STATE.with_borrow_mut(|state| {
         let seen = Seen {
            message: id,
            several: texts > 1,
            large:   files.iter().filter(|file| file.text).all(File::large),
         };
         if let Some(known) = state.seen.iter_mut().find(|known| known.message == id) {
            let same = known.several == seen.several && known.large == seen.large;
            *known = seen;
            return !same;
         }
         if state.seen.len() >= MOST {
            state.seen.remove(0);
         }
         state.seen.push(seen);
         true
      });
      if new {
         defer(Hook::Place.into(), id);
      }
      None
   }

   async fn deferred(_tag: Hook, _id: u64) {
      replace();
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      if tag != Hook::Copy {
         return;
      }
      let names = Value::parse(&payload)
         .and_then(|payload| payload.get("names"))
         .map(|names| names.items())
         .unwrap_or_default()
         .iter()
         .filter_map(Value::text)
         .collect::<Vec<_>>();
      let mut pressed = None;
      for id in pin_ids(&payload) {
         if let Some(message) = find_message(id).await {
            pressed = Some((id, files_of(&message)));
            break;
         }
      }
      let Some((message, files)) = pressed else {
         toast("Couldn't copy the file", ToastKind::Critical);
         return;
      };
      let Some(file) = chosen(&files, &names, message) else {
         toast("Couldn't copy the file", ToastKind::Critical);
         return;
      };
      if file.large() {
         toast(LARGE, ToastKind::Critical);
         return;
      }
      // A second press while the file loads is the same press.
      if STATE.with_borrow_mut(|state| {
         let loading = state.loading.contains(&message);
         if !loading {
            state.loading.push(message);
         }
         loading
      }) {
         return;
      }
      let loaded = contents(file).await;
      STATE.with_borrow_mut(|state| state.loading.retain(|&id| id != message));
      match loaded {
         Ok(text) => copy(&text),
         Err(why) => {
            write(Level::Warn, &format!("a file did not load: {why}"));
            toast("Couldn't copy the file", ToastKind::Critical);
            return;
         },
      }
      toast("Copied to clipboard!", ToastKind::Success);
      let preview = names
         .first()
         .filter(|name| !FOOTERS.contains(&name.as_str()))
         .cloned();
      STATE.with_borrow_mut(|state| state.copied.push((message, preview)));
      replace();
      sleep(COPIED_MS).await;
      STATE.with_borrow_mut(|state| {
         if let Some(at) = state.copied.iter().position(|(id, _)| *id == message) {
            state.copied.remove(at);
         }
      });
      replace();
   }
}
