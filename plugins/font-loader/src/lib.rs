//! Equicord's FontLoader: search Google Fonts and draw Discord in the font
//! picked.
//!
//! Phoenix has no style sheet to import a web font into, so the files the
//! style sheet of Google Fonts names are downloaded and handed to Discord.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::HashMap,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   appearance::{
      Look,
      LookError,
      fonts,
      load_font,
      set_fonts,
   },
   host::{
      defer,
      sleep,
   },
   http::{
      Method,
      Request,
      fetch,
   },
   json::Value as Json,
   log::{
      Level,
      write,
   },
   settings::{
      Field,
      FieldKind,
      Kind,
      SwitchSpec,
      Value,
      define_page,
      get,
   },
   storage,
   types::Place,
   ui::{
      Align,
      BoxHover,
      BoxStyle,
      Button,
      ButtonStyle,
      Component,
      Input,
      InputStyle,
      Justify,
      Label,
      Mounted,
      Node,
      Scroll,
      UiError,
      mount,
      open_page,
   },
};

const SEARCH_URL: &str = "https://fonts.google.com/$rpc/fonts.fe.catalog.actions.metadata.MetadataService/FontSearch";
const CSS_URL: &str = "https://fonts.googleapis.com/css2";
const FILES_URL: &str = "https://fonts.gstatic.com/";
const SELECTED: &str = "selectedFont";
const SEARCH: &str = "fontSearch";
const CODE_BLOCKS: &str = "applyOnCodeBlocks";
const DEBOUNCE_MS: u32 = 300;
/// The client takes 128 MiB of fonts until it closes, so the previews leave
/// room for the fonts picked and skip files of many scripts.
const PREVIEWS_MAX: usize = 64 << 20;
const PREVIEW_MAX: usize = 2 << 20;
/// What a font is applied in, and what its preview shows, as Equicord asks.
const WEIGHTS: &str = "300;400;500;600;700";
const PREVIEW_WEIGHTS: &str = "400;700";

const TAG_PAGE: u32 = 0;
const TAG_QUERY: u32 = 1;
const TAG_RESET: u32 = 2;
/// The first result's card, the others following it.
const TAG_FONT: u32 = 10;

struct Font {
   family:  String,
   name:    String,
   authors: Vec<String>,
}

struct Search {
   _mounted: Mounted,
   /// Holds the selected font's row, when there is one.
   current:  (Node, Option<Node>),
   results:  (Node, Option<Node>),
   fonts:    Vec<Font>,
   /// The two lines of each font's card that show it.
   previews: Vec<[Node; 2]>,
}

thread_local! {
   static SHOWN: RefCell<Option<Look>> = const { RefCell::new(None) };
   /// Counts the fonts applied, so a slow download never replaces a later pick.
   static APPLIED: Cell<u64> = const { Cell::new(0) };
   static PAGE: RefCell<Option<Search>> = const { RefCell::new(None) };
   /// What the client knows each previewed family by, and the bytes they took.
   static PREVIEWED: RefCell<(HashMap<String, String>, usize)> = RefCell::default();
   /// Counts what was typed, so only the newest text is searched and shown.
   static TYPED: Cell<u64> = const { Cell::new(0) };
}

fn quoted(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for c in text.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         c if c.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

fn selected() -> String {
   storage::get(SELECTED)
      .and_then(|json| Json::parse(&json)?.text())
      .unwrap_or_default()
}

/// The name's bytes as a URL's query takes them.
fn encoded(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   for byte in text.bytes() {
      match byte {
         b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*'
         | b'\'' | b'(' | b')' => out.push(char::from(byte)),
         byte => out.push_str(&format!("%{byte:02X}")),
      }
   }
   out
}

/// The font files a Google Fonts style sheet names.
fn font_files(css: &str) -> Vec<String> {
   css.split("url(")
      .skip(1)
      .filter_map(|rest| rest.split_once(')'))
      .map(|(url, _)| url.trim_matches(['"', '\'']))
      .filter(|url| url.starts_with(FILES_URL))
      .map(str::to_owned)
      .collect()
}

async fn download(url: String) -> Result<Vec<u8>, String> {
   let answer = fetch(Request {
      method: Method::Get,
      url,
      headers: Vec::new(),
      body: None,
   })
   .await
   .map_err(|err| format!("{err:?}"))?;
   if answer.status == 200 {
      Ok(answer.body)
   } else {
      Err(format!("status {}", answer.status))
   }
}

/// Hands Discord the family from Google Fonts in `weights`, those it has of
/// them, and returns the name Discord knows it by with the bytes it took. A
/// client that isn't a browser is given TTF files, of which those over `most`
/// bytes are left out.
async fn load(family: &str, weights: &str, most: usize) -> Result<(String, usize), String> {
   let css = download(format!(
      "{CSS_URL}?family={}:wght@{weights}&display=swap",
      encoded(family)
   ))
   .await?;
   let mut name = None;
   let mut took = 0;
   let mut failed = "the style sheet names no file".to_owned();
   for url in font_files(&String::from_utf8_lossy(&css)) {
      let loaded = match download(url).await {
         Ok(bytes) if bytes.len() > most => Err("the file is too large".to_owned()),
         Ok(bytes) => {
            took += bytes.len();
            load_font(bytes).await.map_err(reason)
         },
         Err(err) => Err(err),
      };
      match loaded {
         Ok(families) => {
            let known = families
               .iter()
               .find(|known| known.eq_ignore_ascii_case(family))
               .or(families.first());
            name = name.or_else(|| known.cloned());
         },
         Err(err) => failed = err,
      }
   }
   name.map(|name| (name, took)).ok_or(failed)
}

fn reason(err: LookError) -> String {
   match err {
      LookError::Failed(why) => why,
      LookError::NotOnThisPlatform => "fonts can't be changed on this build".to_owned(),
   }
}

fn show(family: &str) {
   let code = matches!(get(CODE_BLOCKS), Value::Switch(true));
   match set_fonts(family, if code { family } else { "" }) {
      Ok(look) => SHOWN.set(Some(look)),
      Err(err) => {
         SHOWN.set(None);
         write(Level::Warn, &reason(err));
      },
   }
}

async fn apply_font() {
   let applied = APPLIED.get() + 1;
   APPLIED.set(applied);
   let family = selected();
   if family.is_empty() {
      SHOWN.set(None);
      return;
   }
   let installed = fonts().unwrap_or_default();
   if let Some(known) = installed.iter().find(|known| known.eq_ignore_ascii_case(&family)) {
      show(known);
      return;
   }
   let loaded = load(&family, WEIGHTS, usize::MAX).await;
   if APPLIED.get() != applied {
      return;
   }
   match loaded {
      Ok((known, _)) => show(&known),
      Err(why) => {
         SHOWN.set(None);
         write(Level::Warn, &format!("{family} could not be loaded: {why}"));
      },
   }
}

async fn select(family: &str) {
   if let Err(err) = storage::set(SELECTED, &quoted(family)) {
      write(Level::Warn, &format!("saving the font: {}", err.name()));
   }
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page {
         report(show_current(page));
      }
   });
   apply_font().await;
}

fn report(result: Result<(), UiError>) {
   if let Err(err) = result {
      write(Level::Warn, &format!("font search: {}", err.name()));
   }
}

fn read_fonts(body: &[u8]) -> Option<Vec<Font>> {
   let data = Json::parse(std::str::from_utf8(body).ok()?)?;
   let data = data.items();
   let Some(found) = data.get(1) else {
      return Some(Vec::new());
   };
   found
      .items()
      .iter()
      .map(|entry| {
         let entry = entry.items();
         let font = entry.get(1)?.items();
         Some(Font {
            family:  font.first()?.text()?,
            name:    font.get(1).and_then(Json::text).unwrap_or_default(),
            authors: font.get(2).map_or_else(Vec::new, |authors| {
               authors.items().iter().filter_map(Json::text).collect()
            }),
         })
      })
      .collect()
}

async fn search_fonts(query: &str) -> Vec<Font> {
   let header = |name: &str, value: &str| (name.to_owned(), value.to_owned());
   let response = fetch(Request {
      method:  Method::Post,
      url:     SEARCH_URL.to_owned(),
      headers: vec![
         header("content-type", "application/json+protobuf"),
         header("x-user-agent", "grpc-web-javascript/0.1"),
      ],
      body:    Some(
         format!(
            "[[{},null,null,null,null,null,1],[5],null,16]",
            quoted(query)
         )
         .into_bytes(),
      ),
   })
   .await;
   let found = match response {
      Ok(response) => {
         read_fonts(&response.body)
            .ok_or_else(|| format!("unreadable answer, status {}", response.status))
      },
      Err(err) => Err(format!("{err:?}")),
   };
   found.unwrap_or_else(|why| {
      write(Level::Error, &format!("Failed to fetch fonts: {why}"));
      Vec::new()
   })
}

fn plain_box() -> BoxStyle {
   BoxStyle {
      row:          false,
      gap:          0,
      align:        Align::Stretch,
      justify:      Justify::Start,
      wrap:         false,
      fill:         true,
      width:        None,
      min_width:    None,
      max_width:    None,
      height:       None,
      padding:      (0, 0),
      margin:       (0, 0),
      background:   None,
      border:       None,
      border_width: 0,
      radius:       0,
      opacity:      1.0,
      hover:        None,
      pressable:    false,
   }
}

/// Equicord's headings on a card are 16 pixels, its paragraphs 14.
fn label(text: &str, size: u32, weight: u32, opacity: f32) -> Result<Node, UiError> {
   Node::create_label(TAG_PAGE, &Label {
      text: text.to_owned(),
      size,
      weight,
      color: None,
      opacity,
      clip: false,
   })
}

/// Puts `next` in `slot` in place of what it held.
fn fill(slot: &mut (Node, Option<Node>), next: Option<Node>) {
   if let Some(old) = slot.1.take() {
      slot.0.remove(&old);
   }
   if let Some(node) = &next {
      slot.0.insert(node, None);
   }
   slot.1 = next;
}

fn show_current(page: &mut Search) -> Result<(), UiError> {
   let family = selected();
   if family.is_empty() {
      fill(&mut page.current, None);
      return Ok(());
   }
   let row = Node::create_box(TAG_PAGE, &BoxStyle {
      row: true,
      gap: 8,
      align: Align::Center,
      justify: Justify::Between,
      margin: (0, 8),
      ..plain_box()
   })?;
   let text = Node::create_box(TAG_PAGE, &BoxStyle {
      row: true,
      gap: 4,
      fill: false,
      ..plain_box()
   })?;
   text.insert(&label("Current font:", 14, 400, 1.0)?, None);
   text.insert(&label(&family, 14, 700, 1.0)?, None);
   row.insert(&text, None);
   let reset = Node::create(TAG_RESET, &Component::Button(Button {
      label:    "Reset Font".to_owned(),
      icon:     None,
      style:    ButtonStyle::Secondary,
      active:   false,
      disabled: false,
   }))?;
   row.insert(&reset, None);
   fill(&mut page.current, Some(row));
   Ok(())
}

/// Shows each result in its own font, as they come in, until something else is
/// typed.
async fn preview(typed: u64) {
   let installed = fonts().unwrap_or_default();
   for at in 0.. {
      if TYPED.get() != typed {
         return;
      }
      let Some(family) = PAGE.with_borrow(|page| {
         page
            .as_ref()
            .and_then(|page| Some(page.fonts.get(at)?.family.clone()))
      }) else {
         return;
      };
      let known = installed
         .iter()
         .find(|known| known.eq_ignore_ascii_case(&family))
         .cloned()
         .or_else(|| PREVIEWED.with_borrow(|(known, _)| known.get(&family).cloned()));
      let known = match known {
         Some(known) => known,
         None if PREVIEWED.with_borrow(|(_, took)| *took >= PREVIEWS_MAX) => return,
         None => {
            let loaded = load(&family, PREVIEW_WEIGHTS, PREVIEW_MAX).await;
            let Ok((known, took)) = loaded else {
               continue;
            };
            PREVIEWED.with_borrow_mut(|(names, sum)| {
               *sum += took;
               names.insert(family, known.clone());
            });
            known
         },
      };
      if TYPED.get() != typed {
         return;
      }
      PAGE.with_borrow(|page| {
         let lines = page.as_ref().and_then(|page| page.previews.get(at));
         for line in lines.into_iter().flatten() {
            let _ = line.set_label_font(Some(&known));
         }
      });
   }
}

fn card(tag: u32, font: &Font) -> Result<(Node, [Node; 2]), UiError> {
   let border = Some("background-base-low".to_owned());
   let card = Node::create_box(tag, &BoxStyle {
      padding: (16, 16),
      margin: (0, 8),
      background: Some("background-secondary-alt".to_owned()),
      border: border.clone(),
      border_width: 1,
      radius: 8,
      hover: Some(BoxHover {
         background: Some("background-mod-subtle".to_owned()),
         border,
         opacity: 1.0,
      }),
      pressable: true,
      ..plain_box()
   })?;
   let preview = Node::create_box(TAG_PAGE, &BoxStyle {
      gap: 8,
      ..plain_box()
   })?;
   let lines = [
      label(&font.name, 16, 600, 1.0)?,
      label("The quick brown fox jumps over the lazy dog", 14, 400, 1.0)?,
   ];
   for line in &lines {
      preview.insert(line, None);
   }
   card.insert(&preview, None);
   if !font.authors.is_empty() {
      let authors = Node::create_box(TAG_PAGE, &BoxStyle {
         margin: (8, 0),
         ..plain_box()
      })?;
      authors.insert(
         &label(&format!("by {}", font.authors.join(", ")), 14, 400, 0.7)?,
         None,
      );
      card.insert(&authors, None);
   }
   Ok((card, lines))
}

fn show_results(page: &mut Search, found: Vec<Font>) -> Result<(), UiError> {
   page.fonts = found;
   page.previews.clear();
   if page.fonts.is_empty() {
      fill(&mut page.results, None);
      return Ok(());
   }
   let list = Node::create(
      TAG_PAGE,
      &Component::Scroll(Scroll {
         max_height: Some(400),
         columns:    1,
      }),
   )?;
   for (tag, font) in (TAG_FONT..).zip(&page.fonts) {
      let (card, lines) = card(tag, font)?;
      list.insert(&card, None);
      page.previews.push(lines);
   }
   fill(&mut page.results, Some(list));
   Ok(())
}

async fn search(query: String) {
   let typed = TYPED.get() + 1;
   TYPED.set(typed);
   sleep(DEBOUNCE_MS).await;
   if TYPED.get() != typed {
      return;
   }
   let found = if query.is_empty() {
      Vec::new()
   } else {
      search_fonts(&query).await
   };
   if TYPED.get() != typed {
      return;
   }
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page {
         report(show_results(page, found));
      }
   });
   preview(typed).await;
}

/// Builds the search and puts it where `show` does.
fn put(
   titled: bool,
   show: impl FnOnce(&Node) -> Result<Mounted, UiError>,
) -> Result<(), UiError> {
   let root = Node::create_box(TAG_PAGE, &plain_box())?;
   if titled {
      let title = Node::create_box(TAG_PAGE, &BoxStyle {
         margin: (0, 8),
         ..plain_box()
      })?;
      title.insert(&label("Search Google Fonts", 16, 600, 1.0)?, None);
      root.insert(&title, None);
   }
   let hint = Node::create_box(TAG_PAGE, &BoxStyle {
      margin: (0, 8),
      ..plain_box()
   })?;
   hint.insert(
      &label("Click on any font to apply it.", 14, 400, 1.0)?,
      None,
   );
   root.insert(&hint, None);
   let current = Node::create_box(TAG_PAGE, &plain_box())?;
   root.insert(&current, None);
   let query = Node::create(
      TAG_QUERY,
      &Component::Input(Input {
         initial:     String::new(),
         placeholder: "Search fonts...".to_owned(),
         style:       InputStyle::Plain,
         multiline:   false,
      }),
   )?;
   root.insert(&query, None);
   let results = Node::create_box(TAG_PAGE, &BoxStyle {
      margin: (8, 0),
      ..plain_box()
   })?;
   root.insert(&results, None);

   close();
   let mut page = Search {
      _mounted: show(&root)?,
      current:  (current, None),
      results:  (results, None),
      fonts:    Vec::new(),
      previews: Vec::new(),
   };
   show_current(&mut page)?;
   PAGE.set(Some(page));
   Ok(())
}

fn open() -> Result<(), UiError> {
   put(false, |root| open_page("Search Google Fonts", root))
}

/// Puts the search on the settings page in place of the notice `key`, where
/// the client takes nodes there.
fn embed(key: &str) -> Result<(), UiError> {
   put(true, |root| mount(&format!("settings-page:{key}"), root))
}

fn close() {
   TYPED.set(TYPED.get() + 1);
   PAGE.set(None);
}

struct FontLoader;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [http],
   description: "Loads any font from Google Fonts",
   version: "1.0.1",
   min_sunbird: "2026.12.25.1200",
   author: "vMohammad",
)]
impl Plugin for FontLoader {
   async fn init() -> Result<(), String> {
      let embedded = embed(SEARCH).is_ok();
      define_page(&[
         Field {
            key:         SEARCH.to_owned(),
            title:       "Search Google Fonts".to_owned(),
            description: Some("Font Search\nSearch and select Google Fonts".to_owned()),
            kind:        if embedded {
               FieldKind::Notice(false)
            } else {
               FieldKind::Basic(Kind::Button(None))
            },
         },
         Field {
            key:         CODE_BLOCKS.to_owned(),
            title:       "Apply On Code Blocks".to_owned(),
            description: Some("Apply the font to code blocks".to_owned()),
            kind:        FieldKind::Basic(Kind::Switch(SwitchSpec {
               default: false,
               holds:   None,
            })),
         },
      ]);
      defer(TAG_PAGE, 0);
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      apply_font().await;
   }

   async fn setting_pressed(key: String) {
      if key == SEARCH {
         report(open());
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_PAGE, Event::Dismissed) => close(),
         (TAG_QUERY, Event::Input(query)) => search(query).await,
         (TAG_RESET, Event::Press) => select("").await,
         (TAG_FONT.., Event::Press) => {
            let family = PAGE.with_borrow(|page| {
               let font = page.as_ref()?.fonts.get((tag - TAG_FONT) as usize)?;
               Some(font.family.clone())
            });
            if let Some(family) = family {
               select(&family).await;
            }
         },
         _ => {},
      }
   }
}
