//! Port of Equicord's ZipPreview by justjxke.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/zipPreview

mod archive;
mod card;
mod dialog;

use std::{
   cell::RefCell,
   cmp::Ordering,
   collections::{
      BTreeSet,
      HashMap,
   },
};

use archive::Packed;
use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   entities::{
      Attachment,
      Message,
   },
   host::defer,
   http::{
      FetchError,
      Method,
      Request,
      fetch,
   },
   stores::drawn_message,
   surfaces::call,
   types::Place,
   ui::{
      Choice,
      Decorator,
      Glyph,
      GlyphArt,
      Mounted,
      Piece,
      Rendered,
      add_message_click,
      choose,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Detail,
   PieceDetail,
   Surface,
};

const MAX_ZIP_BYTES: usize = 50 * 1024 * 1024;
const MAX_ENTRIES: usize = 1000;
const MAX_PREVIEW_BYTES: usize = 10 * 1024 * 1024;
/// ZIPs held in memory together, past which the one unfolded longest ago goes
/// and folds.
const MAX_HELD_BYTES: usize = 200 * 1024 * 1024;
const TOO_LARGE: &str = "ZIP is too large to preview.";
const CANCELLED: &str = "ZIP preview was cancelled.";
const HOSTS: [&str; 2] = ["https://cdn.discordapp.com", "https://media.discordapp.net"];

const IMAGES: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp"];
const TEXTS: [&str; 28] = [
   "c", "cpp", "cs", "css", "csv", "go", "h", "html", "java", "js", "json", "jsx", "log", "lua",
   "md", "php", "py", "rs", "scss", "sh", "svg", "toml", "ts", "tsx", "txt", "xml", "yaml", "yml",
];

const LINK: &str = "text-link";
const MUTED: &str = "text-muted";
const FOLDER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M2 5a3 3 0 0 1 3-3h3.93a2 2 0 0 1 1.66.9L12 5h7a3 3 0 0 1 3 3v11a3 3 0 0 1-3 3H5a3 3 0 0 1-3-3V5Z"/></svg>"#;
const DOWN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5.3 9.3a1 1 0 0 1 1.4 0l5.3 5.29 5.3-5.3a1 1 0 1 1 1.4 1.42l-6 6a1 1 0 0 1-1.4 0l-6-6a1 1 0 0 1 0-1.42Z"/></svg>"#;
const UP: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5.3 14.7a1 1 0 0 0 1.4 0l5.3-5.29 5.3 5.3a1 1 0 1 0 1.4-1.42l-6-6a1 1 0 0 0-1.4 0l-6 6a1 1 0 0 0 0 1.42Z"/></svg>"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hook {
   Card,
   Click,
   Load,
   Window,
   NextWindow,
   Copy,
   Download,
   Still,
   Mount,
   /// Something to press in a card.
   Slot(u32),
}

impl Hook {
   const PLAIN: [Self; 9] = [
      Self::Card,
      Self::Click,
      Self::Load,
      Self::Window,
      Self::NextWindow,
      Self::Copy,
      Self::Download,
      Self::Still,
      Self::Mount,
   ];
   /// How many slots have tags of their own.
   const SLOTS: u32 = u32::MAX - 9;
}

impl From<Hook> for u32 {
   fn from(hook: Hook) -> Self {
      match hook {
         Hook::Card => 0,
         Hook::Click => 1,
         Hook::Load => 2,
         Hook::Window => 3,
         Hook::NextWindow => 4,
         Hook::Copy => 5,
         Hook::Download => 6,
         Hook::Still => 7,
         Hook::Mount => 8,
         Hook::Slot(slot) => 9 + slot,
      }
   }
}

impl TryFrom<u32> for Hook {
   type Error = ();

   fn try_from(tag: u32) -> Result<Self, ()> {
      Ok(match tag.checked_sub(9) {
         Some(slot) => Self::Slot(slot),
         None => Self::PLAIN[tag as usize],
      })
   }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
   Image,
   Text,
   Unsupported,
}

struct Entry {
   path:      String,
   name:      String,
   extension: String,
   kind:      Kind,
   packed:    Packed,
}

struct Zip {
   data:      Vec<u8>,
   entries:   Vec<Entry>,
   truncated: bool,
}

/// One ZIP by its address.
enum State {
   Pending,
   Ready(Zip),
   Failed(String),
}

/// A ZIP on a message that was unfolded, which keeps its folder when folded.
struct Shown {
   url:  String,
   path: String,
   open: bool,
}

#[derive(Default)]
struct Previews {
   zips:  HashMap<String, State>,
   /// The addresses of the loaded `zips`, the one unfolded longest ago first.
   order: Vec<String>,
   /// By message and the ZIP's place on it.
   shown: HashMap<(u64, usize), Shown>,
   /// Addresses to load.
   asked: Vec<String>,
   /// By message, the ids and addresses of ZIPs whose cards get a preview.
   cards: HashMap<u64, Vec<(u64, String)>>,
}

struct Held {
   card:   Decorator,
   _click: Mounted,
}

thread_local! {
   static PREVIEWS: RefCell<Previews> = RefCell::default();
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

fn is_zip(name: &str) -> bool {
   name
      .len()
      .checked_sub(4)
      .and_then(|at| name.get(at..))
      .is_some_and(|end| end.eq_ignore_ascii_case(".zip"))
}

struct ZipFile {
   id:   Option<u64>,
   name: String,
   url:  String,
}

/// Each ZIP on `message` and on what it forwards.
fn zips_of(message: &Message) -> Vec<ZipFile> {
   let of = |attachments: Vec<Attachment>| {
      attachments.into_iter().filter_map(|file| {
         let name = file.filename().or_else(|| file.title())?;
         let url = file.url().or_else(|| file.proxy_url())?;
         is_zip(&name).then(|| {
            ZipFile {
               id: file.id(),
               name,
               url,
            }
         })
      })
   };
   of(message.attachments())
      .chain(
         message
            .snapshots()
            .iter()
            .flat_map(|snapshot| of(snapshot.attachments())),
      )
      .collect()
}

/// The path and query under `/attachments/` when `url` is one of Discord's.
fn attachment_path(url: &str) -> Option<&str> {
   let path = HOSTS
      .iter()
      .find_map(|host| url.strip_prefix(host))?
      .strip_prefix("/attachments/")?;
   let own = path.split(['?', '#']).next()?;
   let mut parts = own.split('/');
   let mut number = || {
      parts
         .next()
         .is_some_and(|part| !part.is_empty() && part.bytes().all(|letter| letter.is_ascii_digit()))
   };
   let ids = number() && number();
   let rest = parts.collect::<Vec<_>>();
   (ids
      && !own.contains('\\')
      && !own.contains("..")
      && !rest.is_empty()
      && rest.iter().all(|part| !part.is_empty()))
   .then_some(path)
}

fn percent_decoded(text: &str) -> String {
   let bytes = text.as_bytes();
   let mut out = Vec::with_capacity(bytes.len());
   let mut at = 0;
   while let Some(&byte) = bytes.get(at) {
      let coded = (byte == b'%')
         .then(|| text.get(at + 1..at + 3))
         .flatten()
         .and_then(|digits| u8::from_str_radix(digits, 16).ok());
      out.push(coded.unwrap_or(byte));
      at += if coded.is_some() { 3 } else { 1 };
   }
   String::from_utf8_lossy(&out).into_owned()
}

/// Which path goes first in the order of `localeCompare`: symbols, digits and
/// letters in turn, and a small letter before its capital.
fn order(one: &str, other: &str) -> Ordering {
   const SYMBOLS: &str = " _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
   let place = |letter: char| {
      let class = if letter.is_alphabetic() {
         2
      } else {
         u8::from(letter.is_numeric())
      };
      let symbol = if class == 0 {
         SYMBOLS.find(letter).unwrap_or(SYMBOLS.len())
      } else {
         0
      };
      (
         class,
         symbol,
         letter.to_lowercase().next().unwrap_or(letter),
      )
   };
   one.chars()
      .map(place)
      .cmp(other.chars().map(place))
      .then_with(|| {
         one.chars()
            .map(char::is_uppercase)
            .cmp(other.chars().map(char::is_uppercase))
      })
}

fn entry(packed: Packed) -> Entry {
   let path = packed.path.trim_start_matches('/').replace('\\', "/");
   let name = match path.rsplit('/').next() {
      Some(name) if !name.is_empty() => name.to_owned(),
      _ => path.clone(),
   };
   let extension = name
      .rsplit_once('.')
      .map(|(_, extension)| extension.to_lowercase())
      .unwrap_or_default();
   let kind = if packed.size > MAX_PREVIEW_BYTES || extension.is_empty() {
      Kind::Unsupported
   } else if IMAGES.contains(&extension.as_str()) {
      Kind::Image
   } else if TEXTS.contains(&extension.as_str()) {
      Kind::Text
   } else {
      Kind::Unsupported
   };
   Entry {
      path,
      name,
      extension,
      kind,
      packed,
   }
}

fn read(data: Vec<u8>) -> Result<Zip, String> {
   if data.len() > MAX_ZIP_BYTES {
      return Err(TOO_LARGE.to_owned());
   }
   let mut files = archive::list(&data)?;
   let truncated = files.len() > MAX_ENTRIES;
   if truncated {
      files.select_nth_unstable_by(MAX_ENTRIES, |one, other| order(&one.path, &other.path));
      files.truncate(MAX_ENTRIES);
   }
   files.sort_by(|one, other| order(&one.path, &other.path));
   Ok(Zip {
      data,
      entries: files.into_iter().map(entry).collect(),
      truncated,
   })
}

/// Asks before a file of Discord's is fetched, as the original does.
async fn allowed(path: &str) -> bool {
   let name = path
      .split('?')
      .next()
      .and_then(|path| path.rsplit('/').next())
      .filter(|name| !name.is_empty())
      .map_or_else(|| "Unknown attachment".to_owned(), percent_decoded);
   let option = |label: &str| {
      Choice {
         label:  label.to_owned(),
         icon:   None,
         danger: false,
      }
   };
   let picked = choose(
      Some("Preview ZIP attachment".to_owned()),
      Some(format!(
         "Discord is about to fetch this ZIP attachment for preview.\n\nAttachment: {name}\n\nIf \
          you did not request this intentionally, choose Cancel."
      )),
      vec![option("Cancel"), option("Preview ZIP")],
   )
   .await;
   picked == Some(1)
}

const fn reason(status: u16) -> &'static str {
   match status {
      400 => "Bad Request",
      401 => "Unauthorized",
      403 => "Forbidden",
      404 => "Not Found",
      410 => "Gone",
      429 => "Too Many Requests",
      500 => "Internal Server Error",
      502 => "Bad Gateway",
      503 => "Service Unavailable",
      _ => "",
   }
}

async fn load(url: &str) -> Result<Zip, String> {
   let discords = attachment_path(url);
   let url = if let Some(path) = discords {
      if !allowed(path).await {
         return Err(CANCELLED.to_owned());
      }
      format!("{}/attachments/{path}", HOSTS[0])
   } else {
      url.to_owned()
   };
   let response = fetch(Request {
      method: Method::Get,
      url,
      headers: Vec::new(),
      body: None,
   })
   .await
   .map_err(|err| {
      match err {
         FetchError::TooLarge => TOO_LARGE,
         _ => "fetch failed",
      }
      .to_owned()
   })?;
   if !(200..300).contains(&response.status) {
      return Err(if discords.is_some() {
         let status = response.status;
         format!("Fetch failed: {status} {}", reason(status))
      } else {
         "Could not fetch ZIP.".to_owned()
      });
   }
   read(response.body)
}

impl Previews {
   /// Puts the loaded ZIP `url` last in line to go.
   fn used(&mut self, url: &str) {
      self.order.retain(|known| known != url);
      self.order.push(url.to_owned());
   }

   /// Lets the ZIPs unfolded longest ago go while they are too much, and gives
   /// the messages where one folded.
   fn trim(&mut self) -> Vec<u64> {
      let size = |state: &State| {
         match state {
            State::Ready(zip) => zip.data.len(),
            _ => 0,
         }
      };
      let mut held = self.zips.values().map(size).sum::<usize>();
      let mut gone = 0;
      let mut folded = Vec::new();
      for url in &self.order {
         if held <= MAX_HELD_BYTES {
            break;
         }
         gone += 1;
         held -= self.zips.remove(url).as_ref().map_or(0, size);
         for ((message, _), shown) in &mut self.shown {
            if shown.open && shown.url == *url {
               shown.open = false;
               folded.push(*message);
            }
         }
      }
      self.order.drain(..gone);
      folded
   }

   /// Unfolds or folds ZIP `at` of `message`, and whether there is one to load.
   fn toggle(&mut self, message: u64, at: usize, url: String) -> bool {
      let known = self
         .shown
         .remove(&(message, at))
         .filter(|shown| shown.url == url);
      let (was_open, path) = known
         .map(|shown| (shown.open, shown.path))
         .unwrap_or_default();
      if was_open {
         self.shown.insert((message, at), Shown {
            url,
            path,
            open: false,
         });
         return false;
      }
      // A second look at one that failed asks again.
      let new = matches!(self.zips.get(&url), None | Some(State::Failed(_)));
      if new {
         self.zips.insert(url.clone(), State::Pending);
         self.asked.push(url.clone());
      } else if matches!(self.zips.get(&url), Some(State::Ready(_))) {
         self.used(&url);
      }
      self.shown.insert((message, at), Shown {
         url,
         path,
         open: true,
      });
      new
   }

   fn zip(&self, message: u64, at: usize) -> Option<(&Shown, &Zip)> {
      let shown = self.shown.get(&(message, at))?;
      match self.zips.get(&shown.url)? {
         State::Ready(zip) => Some((shown, zip)),
         _ => None,
      }
   }

   fn go(&mut self, message: u64, at: usize, path: String) {
      if let Some(shown) = self.shown.get_mut(&(message, at)) {
         shown.path = path;
      }
   }
}

/// The folders and files of `entries` right in the folder `path`.
fn visible<'zip>(entries: &'zip [Entry], path: &str) -> (Vec<&'zip str>, Vec<usize>) {
   let mut folders = BTreeSet::new();
   let mut files = Vec::new();
   for (at, entry) in entries.iter().enumerate() {
      let rest = if path.is_empty() {
         Some(entry.path.as_str())
      } else {
         entry
            .path
            .strip_prefix(path)
            .and_then(|rest| rest.strip_prefix('/'))
      };
      match rest.map(|rest| rest.split_once('/')) {
         Some(Some((folder, _))) => {
            folders.insert(folder);
         },
         Some(None) => files.push(at),
         None => {},
      }
   }
   (folders.into_iter().collect(), files)
}

#[expect(clippy::cast_precision_loss, reason = "shown with two digits")]
fn format_bytes(bytes: usize) -> String {
   if bytes < 1024 {
      return format!("{bytes} B");
   }
   let kilobytes = bytes as f64 / 1024.0;
   if bytes < 1024 * 1024 {
      format!("{kilobytes:.2} KB")
   } else {
      format!("{:.2} MB", kilobytes / 1024.0)
   }
}

/// `text` with nothing in it read as markdown.
fn plain(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   for letter in text.chars() {
      match letter {
         '\n' | '\r' => out.push(' '),
         letter if letter.is_ascii_punctuation() && !matches!(letter, '/' | '\'' | '"') => {
            out.extend(['\\', letter]);
         },
         letter => out.push(letter),
      }
   }
   out
}

fn link(text: &str) -> String {
   format!("__{}__", plain(text))
}

/// The pieces of a drawing and what goes with each.
#[derive(Default)]
struct Drawing {
   pieces:  Vec<Piece>,
   colors:  Vec<&'static str>,
   presses: Vec<Option<String>>,
}

impl Drawing {
   fn add(&mut self, icon: Option<&str>, text: String, color: &'static str, press: Option<String>) {
      self.pieces.push(Piece {
         text,
         color: None,
         icons: icon
            .map(|svg| {
               Glyph {
                  art:   GlyphArt::Svg(svg.to_owned()),
                  color: None,
                  uri:   None,
               }
            })
            .into_iter()
            .collect(),
      });
      self.colors.push(color);
      self.presses.push(press);
   }

   fn say(&mut self, text: &str) {
      self.add(None, format!("{}\n", plain(text)), MUTED, None);
   }

   fn breadcrumb(&mut self, at: usize, path: &str) {
      if path.is_empty() {
         self.add(Some(FOLDER), "/\n".to_owned(), MUTED, None);
         return;
      }
      self.add(Some(FOLDER), String::new(), MUTED, None);
      self.add(None, link("/"), LINK, Some(format!("up {at} 0")));
      let parts = path.split('/').collect::<Vec<_>>();
      for (depth, part) in parts.iter().enumerate() {
         self.add(None, " ".to_owned(), MUTED, None);
         if depth + 1 == parts.len() {
            self.add(None, format!("{}/\n", plain(part)), MUTED, None);
         } else {
            self.add(
               None,
               link(part),
               LINK,
               Some(format!("up {at} {}", depth + 1)),
            );
         }
      }
   }

   fn files(&mut self, at: usize, zip: &Zip, path: &str) {
      let (folders, files) = visible(&zip.entries, path);
      if folders.is_empty() && files.is_empty() {
         self.say("This folder is empty.");
         return;
      }
      for (row, folder) in folders.iter().enumerate() {
         self.add(
            None,
            format!("{}\n", link(&format!("{folder}/"))),
            LINK,
            Some(format!("folder {at} {row}")),
         );
      }
      for file in files {
         let entry = &zip.entries[file];
         let size = format!(" ({})\n", format_bytes(entry.packed.size));
         if entry.kind == Kind::Unsupported {
            self.add(None, format!("{}{size}", plain(&entry.name)), MUTED, None);
         } else {
            let press = Some(format!("file {at} {file}"));
            self.add(None, link(&entry.name), LINK, press.clone());
            self.add(None, size, MUTED, press);
         }
      }
   }

   fn preview(&mut self, at: usize, state: Option<&State>, path: &str) {
      match state {
         None | Some(State::Pending) => self.say("Loading ZIP preview..."),
         Some(State::Failed(why)) => self.say(why),
         Some(State::Ready(zip)) if zip.entries.is_empty() => self.say("This ZIP is empty."),
         Some(State::Ready(zip)) => {
            self.breadcrumb(at, path);
            if zip.truncated {
               self.say(&format!("Only showing first {MAX_ENTRIES} entries."));
            }
            self.files(at, zip, path);
         },
      }
   }

   fn rendered(self) -> Option<Rendered> {
      let details = self
         .colors
         .iter()
         .zip(&self.presses)
         .map(|(color, press)| {
            PieceDetail {
               color: Some(color),
               press: press.as_deref(),
               ..PieceDetail::default()
            }
         })
         .collect::<Vec<_>>();
      let detail = Detail {
         pieces: &details,
         ..Detail::default()
      };
      call(
         Surface::Decorations.name(),
         DecorationsOp::Detail.name(),
         &detail.json(),
      )
      .ok()?;
      Some(Rendered {
         pieces: self.pieces,
         tint:   None,
      })
   }
}

/// Whether previews go in the files' own cards.
fn in_cards() -> bool {
   !card::refused()
      && call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      )
      .is_ok_and(|parts| DecorationParts::new(parts).has(DecorationPart::FileCards))
}

fn redraw(message: u64) {
   card::refresh(message);
   HELD.with_borrow(|held| {
      if let Some(held) = held {
         held.card.invalidate(Some(message));
      }
   });
}

/// The name of the piece `message_clicked` is asked about.
fn pressed() -> Option<String> {
   let pressed = call(
      Surface::Decorations.name(),
      DecorationsOp::Pressed.name(),
      "null",
   )
   .ok()?;
   Some(pressed.strip_prefix('"')?.strip_suffix('"')?.to_owned())
}

fn open_file(message: u64, at: usize, file: usize) {
   let found = PREVIEWS.with_borrow(|previews| {
      let (_, zip) = previews.zip(message, at)?;
      let entry = zip.entries.get(file)?;
      Some((
         entry.name.clone(),
         entry.kind,
         entry.extension.clone(),
         entry.packed.unpack(&zip.data),
      ))
   });
   match found {
      Some((name, kind, extension, Ok(bytes))) if kind != Kind::Unsupported => {
         dialog::open(name, kind, &extension, bytes);
      },
      // The original unpacks all at once, and shows this in place of the list.
      Some((_, _, _, Err(why))) => {
         PREVIEWS.with_borrow_mut(|previews| {
            if let Some(shown) = previews.shown.get(&(message, at)) {
               previews.zips.insert(shown.url.clone(), State::Failed(why));
            }
         });
         redraw(message);
      },
      _ => {},
   }
}

async fn press_card(slot: u32) {
   let Some((message, at, press)) = card::pressed(slot) else {
      return;
   };
   match press {
      card::Press::Toggle => {
         let loads = PREVIEWS.with_borrow_mut(|previews| {
            let (_, url) = previews.cards.get(&message)?.get(at)?.clone();
            Some(previews.toggle(message, at, url))
         });
         if loads == Some(true) {
            defer(Hook::Load.into(), message);
         }
         redraw(message);
         card::settle(&[message]).await;
      },
      card::Press::Go(path) => {
         PREVIEWS.with_borrow_mut(|previews| previews.go(message, at, path));
         redraw(message);
      },
      card::Press::File(file) => open_file(message, at, file),
   }
}

struct ZipPreview;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, http, files, surfaces],
   description: "Previews ZIP contents inside file attachments.",
   version: "1.1.0",
   author: "justjxke",
   min_sunbird: "2027.01.02.0130",
   tags: Hook,
)]
impl Plugin for ZipPreview {
   async fn init() -> Result<(), String> {
      let card = decorate(
         Hook::Card.into(),
         Decoration::MessageContentMarkup.name(),
         0,
      )
      .map_err(|err| format!("no room under messages: {}", err.name()))?;
      let click = add_message_click(Hook::Click.into())
         .map_err(|err| format!("no presses under messages: {}", err.name()))?;
      HELD.set(Some(Held {
         card,
         _click: click,
      }));
      Ok(())
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      let zips = zips_of(&drawn_message(id)?);
      if zips.is_empty() {
         return None;
      }
      if in_cards()
         && let Some(files) = zips
            .iter()
            .map(|zip| Some((zip.id?, zip.url.clone())))
            .collect::<Option<Vec<_>>>()
      {
         let new = PREVIEWS.with_borrow_mut(|previews| {
            let known = previews.cards.get(&id) == Some(&files);
            previews.cards.insert(id, files);
            !known
         });
         if new {
            defer(Hook::Mount.into(), id);
         }
         return None;
      }
      let mut drawing = Drawing::default();
      PREVIEWS.with_borrow(|previews| {
         for (at, ZipFile { name, url, .. }) in zips.iter().enumerate() {
            let shown = previews
               .shown
               .get(&(id, at))
               .filter(|shown| shown.open && shown.url == *url);
            // Each has its own card there, which tells them apart.
            if zips.len() > 1 {
               drawing.say(name);
            }
            if let Some(shown) = shown {
               drawing.preview(at, previews.zips.get(url), &shown.path);
            }
            let icon = if shown.is_some() { UP } else { DOWN };
            let end = if at + 1 == zips.len() { "" } else { "\n" };
            drawing.add(
               Some(icon),
               end.to_owned(),
               MUTED,
               Some(format!("toggle {at}")),
            );
         }
      });
      drawing.rendered()
   }

   fn message_clicked(_tag: Hook, message: &Message) -> bool {
      let (Some(pressed), Some(id)) = (pressed(), message.id()) else {
         return false;
      };
      let mut words = pressed.split(' ');
      let what = words.next().unwrap_or_default();
      let mut number = || words.next().and_then(|word| word.parse::<usize>().ok());
      let Some(at) = number() else {
         return false;
      };
      let row = number();
      match (what, row) {
         ("toggle", _) => {
            let Some(ZipFile { url, .. }) = zips_of(message).into_iter().nth(at) else {
               return false;
            };
            if PREVIEWS.with_borrow_mut(|previews| previews.toggle(id, at, url)) {
               defer(Hook::Load.into(), id);
            }
         },
         ("up", Some(depth)) => {
            PREVIEWS.with_borrow_mut(|previews| {
               let path = previews.shown.get(&(id, at)).map(|shown| {
                  shown
                     .path
                     .split('/')
                     .take(depth)
                     .collect::<Vec<_>>()
                     .join("/")
               });
               previews.go(id, at, path.unwrap_or_default());
            })
         },
         ("folder", Some(row)) => {
            PREVIEWS.with_borrow_mut(|previews| {
               let path = previews.zip(id, at).and_then(|(shown, zip)| {
                  let (folders, _) = visible(&zip.entries, &shown.path);
                  let folder = folders.get(row)?;
                  Some(if shown.path.is_empty() {
                     (*folder).to_owned()
                  } else {
                     format!("{}/{folder}", shown.path)
                  })
               });
               if let Some(path) = path {
                  previews.go(id, at, path);
               }
            })
         },
         ("file", Some(file)) => {
            open_file(id, at, file);
            return true;
         },
         _ => return false,
      }
      redraw(id);
      true
   }

   async fn deferred(tag: Hook, id: u64) {
      if tag == Hook::Mount {
         let files = PREVIEWS.with_borrow(|previews| previews.cards.get(&id).cloned());
         let shown = files
            .unwrap_or_default()
            .iter()
            .enumerate()
            .all(|(at, (file, url))| card::show((id, at), *file, url));
         if !shown {
            redraw(id);
         }
         return;
      }
      let Some(url) = PREVIEWS.with_borrow_mut(|previews| previews.asked.pop()) else {
         return;
      };
      let loaded = load(&url).await;
      let messages = PREVIEWS.with_borrow_mut(|previews| {
         let mut messages = previews
            .shown
            .iter()
            .filter(|(_, shown)| shown.open && shown.url == url)
            .map(|((message, _), _)| *message)
            .collect::<Vec<_>>();
         let state = match loaded {
            Ok(zip) => {
               previews.used(&url);
               State::Ready(zip)
            },
            Err(why) => State::Failed(why),
         };
         previews.zips.insert(url, state);
         messages.extend(previews.trim());
         messages
      });
      messages.iter().copied().for_each(redraw);
      card::settle(&messages).await;
   }

   async fn ui_event(tag: Hook, event: Event, _place: Place) {
      match (tag, event) {
         (Hook::Window | Hook::NextWindow, Event::Dismissed) => dialog::close(tag),
         (Hook::Copy, Event::Press) => dialog::copy_text(),
         (Hook::Download, Event::Press) => dialog::download().await,
         (Hook::Slot(slot), Event::Press) => press_card(slot).await,
         _ => {},
      }
   }
}
