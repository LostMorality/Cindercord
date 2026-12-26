//! A plugin store: a muffin button in the channel header (and a button in its
//! settings) opens a window that lists what the added plugin repositories
//! offer, installs and removes plugins, manages the repositories, and installs
//! from a link, all through the `plugin-store` surface.

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   host::{
      defer,
      now,
      sleep,
   },
   http::{
      Method,
      Request,
      fetch,
      open_url,
   },
   json::{
      Kind as JsonKind,
      Value,
   },
   log::{
      Level,
      write,
   },
   plugins::all,
   settings::{
      self,
      Kind,
      Spec,
   },
   storage,
   surfaces::call,
   types::{
      Icon,
      Place,
   },
   ui::{
      Align,
      BoxHover,
      BoxStyle,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Dialog,
      DialogSize,
      Input,
      InputStyle,
      Justify,
      Label,
      Mounted,
      Node,
      Scroll,
      Select,
      SelectEntry,
      Toggle,
      UiError,
      choose,
      mount,
      open_wide_dialog,
      toast,
   },
};
use sunbird_sdk::{
   PluginStoreOp,
   Slot,
   Surface,
};

const MUFFIN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 2.5c-4.7 0-8.5 3.1-8.5 7 0 1.3 1 2.3 2.3 2.3h12.4c1.3 0 2.3-1 2.3-2.3 0-3.9-3.8-7-8.5-7Zm-3 4.3a1 1 0 1 1 0 2 1 1 0 0 1 0-2Zm6 0a1 1 0 1 1 0 2 1 1 0 0 1 0-2Zm-3-1.6a1 1 0 1 1 0 2 1 1 0 0 1 0-2Z"/><path d="M5.4 13.3h13.2l-1.4 7.1c-.1.6-.7 1.1-1.3 1.1H8.1c-.6 0-1.2-.5-1.3-1.1l-1.4-7.1Zm4.1 1.7.4 5h1.4l-.3-5H9.5Zm3.3 0-.3 5h1.4l.4-5h-1.5Z"/></svg>"#;

/// Indexes list a few dozen plugins, so anything far larger is a wrong link.
const INDEX_LIMIT: usize = 1 << 20;
/// Cards drawn at first, and added by each press on Show more.
const SHOWN: usize = 60;
/// Cards beside each other.
const COLUMNS: usize = 4;
/// How long what a source listed stands before opening the window reads it
/// again.
const FRESH_MS: u64 = 15 * 60 * 1000;
/// Where a GitHub repo's latest release keeps its index.
const RELEASE_INDEX: &str = "/releases/latest/download/external.json";
/// The storage key of the index links of the sources that are switched off.
const DISABLED: &str = "disabledSources";

/// The deferred call that reads one source.
const DEFER_LOAD: u32 = 1;

const TAG_INERT: u32 = 0;
const TAG_HEADER: u32 = 1;
const TAG_TAB: u32 = 10;
const TAG_SEARCH: u32 = 20;
const TAG_SOURCE_FILTER: u32 = 21;
const TAG_KIND_FILTER: u32 = 22;
const TAG_MORE: u32 = 23;
const TAG_SOURCE_INPUT: u32 = 30;
const TAG_SOURCE_ADD: u32 = 31;
const TAG_LINK_INPUT: u32 = 32;
const TAG_LINK_INSTALL: u32 = 33;
const TAG_FOLDER: u32 = 34;
const TAG_PAGES: u32 = 100;
const PAGE_SPAN: u32 = 800;
// Each of these counts up to the next one.
const TAG_INSTALL: u32 = 10_000;
const TAG_HOMEPAGE: u32 = 20_000;
const TAG_REMOVE_SOURCE: u32 = 30_000;
const TAG_REFRESH: u32 = 40_000;
const TAG_SOURCE_SWITCH: u32 = 50_000;
const TAG_TOGGLE: u32 = 60_000;
const TAG_UNINSTALL: u32 = 70_000;
const TAG_SETTINGS: u32 = 80_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
   Browse,
   Installed,
   Sources,
   About,
}

const TABS: [(Tab, &str); 4] = [
   (Tab::Browse, "Browse"),
   (Tab::Installed, "Installed"),
   (Tab::Sources, "Sources"),
   (Tab::About, "How it works"),
];

/// What the Browse tab lists.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Listed {
   Runnable,
   All,
   Wasm,
   JavaScript,
   Elsewhere,
}

const KINDS: [(Listed, &str); 5] = [
   (Listed::Runnable, "Runs on Cindercord"),
   (Listed::All, "Everything"),
   (Listed::Wasm, "Cindercord plugins"),
   (Listed::JavaScript, "JavaScript plugins"),
   (Listed::Elsewhere, "Can't run here"),
];

impl Listed {
   const fn holds(self, listing: &Listing) -> bool {
      match self {
         Self::Runnable => !listing.elsewhere,
         Self::All => true,
         Self::Wasm => listing.wasm && !listing.elsewhere,
         Self::JavaScript => !listing.wasm && !listing.elsewhere,
         Self::Elsewhere => listing.elsewhere,
      }
   }
}

/// A plugin a repository lists.
#[derive(Clone)]
struct Listing {
   name:        String,
   description: String,
   version:     Option<String>,
   warning:     Option<String>,
   url:         String,
   /// The index link of the source it is from.
   source:      String,
   wasm:        bool,
   /// Built for another platform (mobile), so it can't run here.
   elsewhere:   bool,
}

struct Source {
   /// Its index's link.
   url:      String,
   on:       bool,
   loading:  bool,
   problem:  Option<String>,
   listings: Option<Vec<Listing>>,
   /// When `listings` were read.
   at:       u64,
}

/// An installed plugin.
#[derive(Clone)]
struct Owned {
   name:     String,
   title:    String,
   version:  Option<String>,
   author:   Option<String>,
   enabled:  bool,
   state:    String,
   error:    Option<String>,
   kind:     String,
   settings: bool,
}

struct Page {
   tag:      u32,
   _root:    Node,
   _footer:  Node,
   subtitle: Node,
   scroll:   Node,
   body:     Node,
   _shown:   Mounted,
}

struct State {
   header:   Option<(Node, Mounted)>,
   page:     Option<Page>,
   opened:   u32,
   tab:      Tab,
   query:    String,
   /// The search gets the cursor as the Browse tab is drawn next.
   focuses:  bool,
   /// The index link of the one source to show, or every source.
   filter:   Option<String>,
   kind:     Listed,
   /// How many cards the Browse tab draws at most.
   limit:    usize,
   sources:  Vec<Source>,
   /// Listings drawn on the Browse tab, by card.
   drawn:    Vec<Listing>,
   owned:    Vec<Owned>,
   /// Text typed into the Sources and link boxes.
   typed:    String,
   link:     String,
   /// Whether the typed source is being read, and why the last was refused.
   checking: bool,
   refusal:  Option<String>,
   /// The Add button, which waits for something to be typed.
   add:      Option<Node>,
   /// What is being installed, while it is.
   step:     Option<String>,
   /// The Browse result list, swapped as the search is typed.
   results:  Option<(Node, Node)>,
}

impl State {
   /// Takes `sources` in place of the ones known, keeping what those listed.
   fn keep_sources(&mut self, sources: Vec<Source>) {
      let mut known = std::mem::take(&mut self.sources);
      self.sources = sources
         .into_iter()
         .map(|source| {
            known
               .iter()
               .position(|old| old.url == source.url)
               .map_or(source, |at| known.swap_remove(at))
         })
         .collect();
      if let Some(filter) = &self.filter
         && !self
            .sources
            .iter()
            .any(|source| source.on && source.url == *filter)
      {
         self.filter = None;
      }
   }
}

impl Default for State {
   fn default() -> Self {
      Self {
         header:   None,
         page:     None,
         opened:   0,
         tab:      Tab::Browse,
         query:    String::new(),
         focuses:  false,
         filter:   None,
         kind:     Listed::Runnable,
         limit:    SHOWN,
         sources:  Vec::new(),
         drawn:    Vec::new(),
         owned:    Vec::new(),
         typed:    String::new(),
         link:     String::new(),
         checking: false,
         refusal:  None,
         add:      None,
         step:     None,
         results:  None,
      }
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

// ---------------------------------------------------------------------------
// Plugin store
// ---------------------------------------------------------------------------

fn json_string(value: &str) -> String {
   let mut out = String::with_capacity(value.len() + 2);
   out.push('"');
   for c in value.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

fn surface_error(err: UiError) -> String {
   match err {
      UiError::NotFoundInThisBuild | UiError::NotOnThisPlatform => {
         "this build has no plugin store".to_owned()
      },
      UiError::Refused => "the plugin store refused it".to_owned(),
      UiError::Invalid => "the plugin store didn't take it".to_owned(),
      UiError::WrongKind | UiError::Failed => "it didn't work, see the log".to_owned(),
   }
}

fn store(op: &str, args: &str) -> Result<Value, UiError> {
   let answer = call(Surface::PluginStore.name(), op, args)?;
   Ok(Value::parse(&answer).unwrap_or_else(|| Value::parse("null").expect("null parses")))
}

fn text_of(item: &Value, key: &str) -> Option<String> {
   item
      .get(key)
      .and_then(|value| value.text())
      .filter(|text| !text.is_empty())
}

fn load_owned() -> Result<Vec<Owned>, String> {
   let list = store("list", "{}").map_err(surface_error)?;
   let mut owned = list
      .items()
      .into_iter()
      .filter_map(|item| {
         let name = text_of(&item, "name")?;
         Some(Owned {
            version: text_of(&item, "version"),
            author: text_of(&item, "author"),
            title: text_of(&item, "title").unwrap_or_else(|| name.clone()),
            enabled: item
               .get("enabled")
               .and_then(|on| on.boolean())
               .unwrap_or(false),
            state: text_of(&item, "state").unwrap_or_default(),
            error: text_of(&item, "error"),
            kind: text_of(&item, "kind").unwrap_or_default(),
            settings: item
               .get("has_settings")
               .and_then(|on| on.boolean())
               .unwrap_or(false),
            name,
         })
      })
      .collect::<Vec<_>>();
   owned.sort_by_key(|plugin| plugin.title.to_lowercase());
   Ok(owned)
}

fn load_sources() -> Result<Vec<Source>, String> {
   let list = store("repositories", "{}").map_err(surface_error)?;
   let off = storage::get(DISABLED)
      .and_then(|saved| Value::parse(&saved))
      .map(|saved| saved.items())
      .unwrap_or_default()
      .iter()
      .filter_map(Value::text)
      .collect::<Vec<_>>();
   Ok(list
      .items()
      .into_iter()
      .filter_map(|item| {
         let url = text_of(&item, "url")?;
         Some(Source {
            on: !off.contains(&url),
            url,
            loading: false,
            problem: None,
            listings: None,
            at: 0,
         })
      })
      .collect())
}

/// The `owner/repo` whose latest release holds the index at `url`.
fn repository(url: &str) -> Option<&str> {
   url.strip_prefix("https://github.com/")
      .and_then(|rest| rest.strip_suffix(RELEASE_INDEX))
      .filter(|repo| repo.split('/').count() == 2)
}

fn source_name(url: &str) -> String {
   repository(url).unwrap_or(url).to_owned()
}

fn homepage(source: &str) -> Option<String> {
   repository(source).map(|repo| format!("https://github.com/{repo}"))
}

/// The index `typed` stands for, a link to one or a GitHub repo, as the host
/// reads it.
fn index_url(typed: &str) -> Result<String, String> {
   let part = |part: &str| {
      !part.is_empty()
         && part
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
   };
   let release = |path: &str| {
      let mut parts = path.split('/').filter(|part| !part.is_empty());
      match (parts.next(), parts.next(), parts.next()) {
         (Some(owner), Some(repo), None) if part(owner) && part(repo) => {
            Some(format!(
               "https://github.com/{owner}/{}{RELEASE_INDEX}",
               repo.trim_end_matches(".git")
            ))
         },
         _ => None,
      }
   };
   if typed.chars().any(char::is_whitespace) {
      return Err("That isn't a link.".to_owned());
   }
   if let Some(rest) = typed.strip_prefix("https://") {
      let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
      if host.is_empty() {
         return Err("That isn't a link.".to_owned());
      }
      let path = path.split(['?', '#']).next().unwrap_or_default();
      let named = host
         .eq_ignore_ascii_case("github.com")
         .then(|| release(path))
         .flatten();
      return Ok(named.unwrap_or_else(|| typed.to_owned()));
   }
   if typed.contains("://") {
      return Err("The link has to start with https://.".to_owned());
   }
   release(typed).ok_or_else(|| "That isn't a link.".to_owned())
}

// ---------------------------------------------------------------------------
// Reading indexes
// ---------------------------------------------------------------------------

/// `location` read against `base`, the way a browser follows a link.
fn resolve(base: &str, location: &str) -> String {
   if location.starts_with("https://") || location.starts_with("http://") {
      return location.to_owned();
   }
   let (scheme, rest) = base.split_once("://").unwrap_or(("https", base));
   if let Some(path) = location.strip_prefix("//") {
      return format!("{scheme}://{path}");
   }
   let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
   if location.starts_with('/') {
      return format!("{scheme}://{authority}{location}");
   }
   let path = rest[authority.len()..]
      .split(['?', '#'])
      .next()
      .unwrap_or_default();
   let folder = path.rfind('/').map_or("/", |end| &path[..=end]);
   format!("{scheme}://{authority}{folder}{location}")
}

fn plugin_name(name: &str) -> bool {
   (1..=64).contains(&name.len())
      && name
         .bytes()
         .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Whether a listing's `platform` leaves out the desktop app.
fn elsewhere(platform: Option<Value>) -> bool {
   let Some(platform) = platform else {
      return false;
   };
   let names = match platform.kind() {
      JsonKind::Text => platform.text().into_iter().collect::<Vec<_>>(),
      JsonKind::Array => {
         platform
            .items()
            .into_iter()
            .filter_map(|item| item.text())
            .collect()
      },
      _ => return false,
   };
   !names.is_empty()
      && !names.iter().any(|name| {
         matches!(
            name.to_ascii_lowercase().as_str(),
            "desktop" | "all" | "any"
         )
      })
}

fn parse_index(index: &str, body: &[u8]) -> Result<Vec<Listing>, String> {
   if body.len() > INDEX_LIMIT {
      return Err("the index is too large".to_owned());
   }
   let text = std::str::from_utf8(body).map_err(|_| "the index is not text".to_owned())?;
   let json = Value::parse(text).ok_or_else(|| "the index is not JSON".to_owned())?;
   if json.kind() != JsonKind::Array {
      return Err("it is not a plugin index".to_owned());
   }
   let mut listed: Vec<Listing> = Vec::new();
   for item in json.items() {
      let Some(name) = text_of(&item, "name").filter(|name| plugin_name(name)) else {
         continue;
      };
      if listed.iter().any(|other| other.name == name) {
         continue;
      }
      let link = text_of(&item, "url");
      let wasm = match text_of(&item, "format").as_deref() {
         Some("wasm") => true,
         Some(_) => false,
         None => {
            link.as_deref().is_some_and(|url| {
               url.split(['?', '#'])
                  .next()
                  .unwrap_or_default()
                  .to_ascii_lowercase()
                  .ends_with(".wasm")
            })
         },
      };
      let url = match link {
         Some(url) => resolve(index, url.trim()),
         None => {
            resolve(
               index,
               &format!("{name}.{}", if wasm { "wasm" } else { "js" }),
            )
         },
      };
      if !url.starts_with("https://") {
         continue;
      }
      listed.push(Listing {
         description: text_of(&item, "description").unwrap_or_default(),
         version: text_of(&item, "version"),
         warning: text_of(&item, "warning"),
         url,
         source: index.to_owned(),
         wasm,
         elsewhere: elsewhere(item.get("platform")),
         name,
      });
   }
   Ok(listed)
}

async fn fetch_index(url: &str) -> Result<Vec<Listing>, String> {
   let response = fetch(Request {
      method:  Method::Get,
      url:     url.to_owned(),
      headers: vec![("accept".to_owned(), "application/json".to_owned())],
      body:    None,
   })
   .await
   .map_err(|err| format!("{err:?}"))?;
   if response.status != 200 {
      let host = url
         .strip_prefix("https://")
         .and_then(|rest| rest.split('/').next())
         .unwrap_or(url);
      return Err(format!("{host} answered with {}", response.status));
   }
   parse_index(url, &response.body)
}

/// What `deferred` knows the source at `url` by.
fn source_id(url: &str) -> u64 {
   url.bytes().fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
      (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
   })
}

fn start_load(url: &str) {
   STATE.with_borrow_mut(|state| {
      if let Some(source) = state.sources.iter_mut().find(|source| source.url == url)
         && !source.loading
      {
         source.loading = true;
         source.problem = None;
         defer(DEFER_LOAD, source_id(url));
      }
   });
}

/// Reads the sources that are on and not read lately, each on its own.
fn load_all() {
   let due = STATE.with_borrow(|state| {
      state
         .sources
         .iter()
         .filter(|source| {
            let fresh = source.listings.is_some() && now().saturating_sub(source.at) < FRESH_MS;
            source.on && !source.loading && !fresh
         })
         .map(|source| source.url.clone())
         .collect::<Vec<_>>()
   });
   if due.is_empty() {
      return;
   }
   for url in &due {
      start_load(url);
   }
   redraw();
}

async fn load_source(id: u64) {
   let url = STATE.with_borrow(|state| {
      let source = state
         .sources
         .iter()
         .find(|source| source_id(&source.url) == id)?;
      Some(source.url.clone())
   });
   let Some(url) = url else {
      return;
   };
   let found = fetch_index(&url).await;
   STATE.with_borrow_mut(|state| {
      let Some(source) = state.sources.iter_mut().find(|source| source.url == url) else {
         return;
      };
      source.loading = false;
      match found {
         Ok(listings) => {
            source.listings = Some(listings);
            source.at = now();
            source.problem = None;
         },
         Err(err) => {
            write(Level::Warn, &format!("reading {url}: {err}"));
            source.listings = None;
            source.problem = Some(err);
         },
      }
   });
   loaded();
}

/// Draws what a source answered. The search box keeps what is typed in it
/// unless a note over the cards comes or goes.
fn loaded() {
   let cards_only = STATE.with_borrow_mut(|state| {
      let words = subtitle(state);
      if let Some(page) = &state.page {
         let _ = page.subtitle.update_label(&words);
      }
      state.tab == Tab::Browse && state.sources.iter().all(|source| source.problem.is_none())
   });
   if cards_only {
      redraw_results();
   } else {
      redraw();
   }
}

/// Takes over the host's list of sources after a change to it.
fn sync_sources() {
   match load_sources() {
      Ok(sources) => STATE.with_borrow_mut(|state| state.keep_sources(sources)),
      Err(err) => toast(&format!("Couldn't list the sources: {err}")),
   }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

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

fn column(gap: u32) -> Result<Node, UiError> {
   Node::create_box(TAG_INERT, &BoxStyle { gap, ..plain_box() })
}

fn row(gap: u32, margin: (u32, u32)) -> Result<Node, UiError> {
   Node::create_box(TAG_INERT, &BoxStyle {
      row: true,
      gap,
      align: Align::Center,
      margin,
      ..plain_box()
   })
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Label {
   Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   }
}

/// Equicord's text sizes are 12, 14, 16 and 20 pixels.
fn text(value: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(TAG_INERT, &label(value, size, weight, color))
}

fn meta(value: &str) -> Result<Node, UiError> {
   text(value, 12, 400, "text-muted")
}

fn heading(value: &str, first: bool) -> Result<Node, UiError> {
   let holder = Node::create_box(TAG_INERT, &BoxStyle {
      margin: (if first { 0 } else { 24 }, 0),
      ..plain_box()
   })?;
   holder.insert(&text(value, 20, 600, "text-strong")?, None);
   Ok(holder)
}

fn control(label: &str, style: ButtonStyle, disabled: bool) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style,
      active: false,
      disabled,
   })
}

fn button(tag: u32, label: &str, style: ButtonStyle, disabled: bool) -> Result<Node, UiError> {
   Node::create(tag, &control(label, style, disabled))
}

fn switch(tag: u32, on: bool) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Toggle(Toggle {
         label: String::new(),
         on,
      }),
   )
}

/// A text box, with the cursor in it if it `focuses`.
fn input(
   tag: u32,
   initial: &str,
   placeholder: &str,
   focuses: bool,
) -> Result<Node, UiError> {
   let holder = Node::create_box(TAG_INERT, &BoxStyle {
      min_width: Some(220),
      ..plain_box()
   })?;
   let field = Node::create(
      tag,
      &Component::Input(Input {
         initial:     initial.to_owned(),
         placeholder: placeholder.to_owned(),
         style:       InputStyle::Plain,
         multiline:   false,
      }),
   )?;
   if focuses {
      let _ = field.focus_input();
   }
   holder.insert(&field, None);
   Ok(holder)
}

fn picker(tag: u32, entries: Vec<SelectEntry>, selected: String) -> Result<Node, UiError> {
   let holder = Node::create_box(TAG_INERT, &BoxStyle {
      fill: false,
      width: Some(220),
      min_width: Some(220),
      ..plain_box()
   })?;
   holder.insert(
      &Node::create_select(tag, &Select {
         entries,
         selected: Some(selected),
      })?,
      None,
   );
   Ok(holder)
}

/// A bar with a colored edge: a step that runs or something to know.
fn note(stripe: &str, message: &str, press: Option<(u32, &str)>) -> Result<Node, UiError> {
   let bar = Node::create_box(TAG_INERT, &BoxStyle {
      row: true,
      margin: (0, 12),
      background: Some("background-mod-normal".to_owned()),
      radius: 8,
      ..plain_box()
   })?;
   bar.insert(
      &Node::create_box(TAG_INERT, &BoxStyle {
         fill: false,
         width: Some(4),
         min_width: Some(4),
         background: Some(stripe.to_owned()),
         radius: 2,
         ..plain_box()
      })?,
      None,
   );
   let inside = Node::create_box(TAG_INERT, &BoxStyle {
      row: true,
      gap: 12,
      align: Align::Center,
      justify: Justify::Between,
      padding: (12, 10),
      ..plain_box()
   })?;
   inside.insert(&text(message, 14, 400, "text-default")?, None);
   if let Some((tag, label)) = press {
      inside.insert(&button(tag, label, ButtonStyle::Secondary, false)?, None);
   }
   bar.insert(&inside, None);
   Ok(bar)
}

fn stem(name: &str) -> String {
   let lower = name.trim().to_ascii_lowercase();
   lower
      .strip_suffix(".wasm")
      .or_else(|| lower.strip_suffix(".js"))
      .unwrap_or(&lower)
      .to_owned()
}

fn numbers(version: &str) -> Option<Vec<u64>> {
   version.split('.').map(|part| part.parse().ok()).collect()
}

fn newer(installed: &str, available: &str) -> bool {
   match (numbers(installed), numbers(available)) {
      (Some(installed), Some(available)) => available > installed,
      _ => installed != available,
   }
}

fn shown_version(version: &str) -> String {
   if version.starts_with('v') {
      version.to_owned()
   } else {
      format!("v{version}")
   }
}

/// Where in `listing` the query is: 0 in its name, 1 elsewhere.
fn rank(listing: &Listing, query: &str) -> Option<u8> {
   if listing.name.to_lowercase().contains(query) {
      return Some(0);
   }
   // Descriptions match from the start of a word, as the original's do.
   let description = listing.description.to_lowercase();
   description
      .match_indices(query)
      .any(|(at, _)| {
         !description[..at]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
      })
      .then_some(1)
}

/// The listings the Browse tab shows, a name's match before a description's.
fn found(state: &State) -> Vec<Listing> {
   let query = state.query.trim().to_lowercase();
   let mut list = state
      .sources
      .iter()
      .filter(|source| source.on && state.filter.as_ref().is_none_or(|url| *url == source.url))
      .flat_map(|source| source.listings.iter().flatten())
      .filter(|listing| state.kind.holds(listing))
      .filter_map(|listing| Some((rank(listing, &query)?, listing.name.to_lowercase(), listing)))
      .collect::<Vec<_>>();
   list.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
   list
      .into_iter()
      .map(|(_, _, listing)| listing.clone())
      .collect()
}

fn badge(listing: &Listing) -> Result<Node, UiError> {
   let (words, fill, color) = if listing.elsewhere {
      ("Can't run here", "background-mod-strong", "text-muted")
   } else if listing.wasm {
      ("Cindercord plugin", "brand-500", "#ffffff")
   } else {
      ("JavaScript plugin", "#3e82e5", "#ffffff")
   };
   let badge = Node::create_box(TAG_INERT, &BoxStyle {
      fill: false,
      padding: (6, 2),
      background: Some(fill.to_owned()),
      radius: 4,
      ..plain_box()
   })?;
   badge.insert(&text(words, 11, 600, color)?, None);
   Ok(badge)
}

fn card(state: &State, listing: &Listing, index: u32) -> Result<Node, UiError> {
   let card = Node::create_box(TAG_INERT, &BoxStyle {
      gap: 6,
      justify: Justify::Between,
      padding: (12, 12),
      background: Some("background-mod-subtle".to_owned()),
      border: Some("border-subtle".to_owned()),
      border_width: 1,
      radius: 8,
      opacity: if listing.elsewhere { 0.8 } else { 1.0 },
      hover: Some(BoxHover {
         background: Some("background-mod-normal".to_owned()),
         border:     Some("border-subtle".to_owned()),
         opacity:    if listing.elsewhere { 0.8 } else { 1.0 },
      }),
      ..plain_box()
   })?;
   let body = column(6)?;
   let head = Node::create_box(TAG_INERT, &BoxStyle {
      row: true,
      gap: 8,
      align: Align::Start,
      justify: Justify::Between,
      ..plain_box()
   })?;
   let name = column(0)?;
   name.insert(&text(&listing.name, 16, 600, "text-strong")?, None);
   head.insert(&name, None);
   head.insert(&badge(listing)?, None);
   body.insert(&head, None);
   if let Some(version) = &listing.version {
      body.insert(&meta(&shown_version(version))?, None);
   }
   let description = if listing.description.is_empty() {
      "No description."
   } else {
      &listing.description
   };
   body.insert(&text(description, 14, 400, "text-default")?, None);
   if let Some(warning) = &listing.warning {
      body.insert(&text(warning, 12, 400, "text-feedback-warning")?, None);
   }
   card.insert(&body, None);

   let foot = column(6)?;
   foot.insert(
      &meta(&format!("From {}", source_name(&listing.source)))?,
      None,
   );
   let actions = row(6, (4, 0))?;
   let have = state
      .owned
      .iter()
      .find(|plugin| stem(&plugin.name) == stem(&listing.name));
   if !listing.elsewhere {
      let update = have.is_some_and(|plugin| {
         match (&plugin.version, &listing.version) {
            (Some(installed), Some(available)) => newer(installed, available),
            _ => false,
         }
      });
      let (words, style) = match (have, update) {
         (Some(_), true) => ("Update", ButtonStyle::Primary),
         (Some(_), false) => ("Installed", ButtonStyle::Secondary),
         (None, _) => ("Install", ButtonStyle::Primary),
      };
      let off = state.step.is_some() || (have.is_some() && !update);
      actions.insert(&button(TAG_INSTALL + index, words, style, off)?, None);
   }
   if homepage(&listing.source).is_some() {
      let words = if listing.elsewhere {
         "Open page"
      } else {
         "Source"
      };
      actions.insert(
         &button(TAG_HOMEPAGE + index, words, ButtonStyle::Secondary, false)?,
         None,
      );
   }
   foot.insert(&actions, None);
   card.insert(&foot, None);
   Ok(card)
}

/// The Browse cards for the current search, and which listing each card is.
fn results(state: &State) -> Result<(Node, Vec<Listing>), UiError> {
   let list = column(12)?;
   let mut found = found(state);
   if found.is_empty() {
      let words = if state.sources.is_empty() {
         "No sources yet. Add one on the Sources tab."
      } else if state
         .sources
         .iter()
         .any(|source| source.on && source.loading)
      {
         "Loading plugins..."
      } else {
         "No plugins match."
      };
      let empty = Node::create_box(TAG_INERT, &BoxStyle {
         row: true,
         justify: Justify::Center,
         padding: (0, 40),
         ..plain_box()
      })?;
      empty.insert(&text(words, 14, 400, "text-muted")?, None);
      list.insert(&empty, None);
      return Ok((list, found));
   }
   let more = found.len().saturating_sub(state.limit);
   found.truncate(state.limit);
   for (at, chunk) in found.chunks(COLUMNS).enumerate() {
      let line = Node::create_box(TAG_INERT, &BoxStyle {
         row: true,
         gap: 12,
         ..plain_box()
      })?;
      for (column, listing) in chunk.iter().enumerate() {
         let index = u32::try_from(at * COLUMNS + column).unwrap_or(0);
         line.insert(&card(state, listing, index)?, None);
      }
      // The last line's cards stay as wide as the others.
      for _ in chunk.len()..COLUMNS {
         line.insert(&column(0)?, None);
      }
      list.insert(&line, None);
   }
   if more > 0 {
      let foot = Node::create_box(TAG_INERT, &BoxStyle {
         row: true,
         justify: Justify::Center,
         margin: (16, 0),
         ..plain_box()
      })?;
      foot.insert(
         &button(
            TAG_MORE,
            &format!("Show more ({more})"),
            ButtonStyle::Secondary,
            false,
         )?,
         None,
      );
      list.insert(&foot, None);
   }
   Ok((list, found))
}

fn browse(state: &mut State, body: &Node) -> Result<(), UiError> {
   let focuses = std::mem::take(&mut state.focuses);
   let bar = row(8, (0, 12))?;
   bar.insert(
      &input(
         TAG_SEARCH,
         &state.query,
         "Search plugins, descriptions and authors",
         focuses,
      )?,
      None,
   );
   let mut entries = vec![SelectEntry {
      value: String::new(),
      label: "All sources".to_owned(),
   }];
   entries.extend(
      state
         .sources
         .iter()
         .filter(|source| source.on)
         .map(|source| {
            SelectEntry {
               value: source.url.clone(),
               label: source_name(&source.url),
            }
   }),
   );
   bar.insert(
      &picker(TAG_SOURCE_FILTER, entries, state.filter.clone().unwrap_or_default())?,
      None,
   );
   let kinds = KINDS
      .iter()
      .enumerate()
      .map(|(index, (_, label))| {
         SelectEntry {
            value: index.to_string(),
            label: (*label).to_owned(),
         }
      })
      .collect();
   let picked = KINDS
      .iter()
      .position(|(kind, _)| *kind == state.kind)
      .unwrap_or(0);
   bar.insert(&picker(TAG_KIND_FILTER, kinds, picked.to_string())?, None);
   body.insert(&bar, None);
   for source in state.sources.iter().filter(|source| source.on) {
      if let Some(problem) = &source.problem {
         let words = format!("{} didn't load: {problem}", source_name(&source.url));
         body.insert(&note("status-danger", &words, None)?, None);
      }
   }
   let holder = column(0)?;
   let (list, drawn) = results(state)?;
   holder.insert(&list, None);
   body.insert(&holder, None);
   state.drawn = drawn;
   state.results = Some((holder, list));
   Ok(())
}

/// One line of a list: words on the left, and a line under it.
fn list_row(title: &str, lines: &[(String, &str)]) -> Result<(Node, Node), UiError> {
   let whole = column(0)?;
   let line = Node::create_box(TAG_INERT, &BoxStyle {
      row: true,
      gap: 8,
      align: Align::Center,
      padding: (0, 10),
      ..plain_box()
   })?;
   let words = column(0)?;
   words.insert(&text(title, 14, 600, "text-default")?, None);
   for (value, color) in lines {
      words.insert(&text(value, 12, 400, color)?, None);
   }
   line.insert(&words, None);
   whole.insert(&line, None);
   whole.insert(
      &Node::create_box(TAG_INERT, &BoxStyle {
         height: Some(1),
         background: Some("border-subtle".to_owned()),
         ..plain_box()
      })?,
      None,
   );
   Ok((whole, line))
}

fn installed(state: &State, body: &Node) -> Result<(), UiError> {
   const KINDS: [(&str, &str); 3] = [
      ("wasm", "Cindercord plugins"),
      ("js", "JavaScript plugins"),
      ("equicord", "Equicord plugins"),
   ];
   let me = env!("CARGO_PKG_NAME");
   let busy = state.step.is_some();
   let mut first = true;
   for (kind, title) in KINDS {
      let mut plugins = state
         .owned
         .iter()
         .zip(0_u32..)
         .filter(|(plugin, _)| plugin.kind == kind)
         .peekable();
      if plugins.peek().is_none() {
         continue;
      }
      body.insert(&heading(title, first)?, None);
      first = false;
      for (plugin, index) in plugins {
         let name = plugin.version.as_ref().map_or_else(
            || plugin.title.clone(),
            |version| format!("{} {}", plugin.title, shown_version(version)),
         );
         let mut about = plugin.name.clone();
         if let Some(author) = &plugin.author {
            about = format!("by {author} \u{b7} {about}");
         }
         let mut lines = vec![(about, "text-muted")];
         match plugin.state.as_str() {
            "failed" => {
               let why = plugin
                  .error
                  .as_deref()
                  .unwrap_or("It didn't start, see the log");
               lines.push((why.to_owned(), "text-feedback-critical"));
            },
            "unsupported" => {
               lines.push(("Can't run here".to_owned(), "text-feedback-critical"));
            },
            _ => {},
         }
         let (whole, line) = list_row(&name, &lines)?;
         if plugin.settings {
            line.insert(
               &button(TAG_SETTINGS + index, "Settings", ButtonStyle::Secondary, false)?,
               None,
            );
         }
         if plugin.state != "unsupported" && plugin.name != me {
            line.insert(&switch(TAG_TOGGLE + index, plugin.enabled)?, None);
         }
         if plugin.name != me && kind != "equicord" {
            line.insert(
               &button(TAG_UNINSTALL + index, "Remove", ButtonStyle::Danger, busy)?,
               None,
            );
         }
         body.insert(&whole, None);
      }
   }
   if first {
      body.insert(&text("None yet.", 14, 400, "text-muted")?, None);
   }
   let foot = row(8, (12, 0))?;
   foot.insert(
      &button(TAG_FOLDER, "Open plugin folder", ButtonStyle::Secondary, false)?,
      None,
   );
   body.insert(&foot, None);
   Ok(())
}

fn count(found: usize) -> String {
   format!("{found} {}", if found == 1 { "plugin" } else { "plugins" })
}

fn add_button(state: &State) -> Component {
   control(
      if state.checking { "Checking..." } else { "Add" },
      ButtonStyle::Primary,
      state.checking || state.typed.trim().is_empty(),
   )
}

fn sources(state: &mut State, body: &Node) -> Result<(), UiError> {
   body.insert(&heading("Add your own source", true)?, None);
   body.insert(
      &text(
         "Paste a GitHub repo that publishes a plugin index, or a link to an index itself.",
         14,
         400,
         "text-muted",
      )?,
      None,
   );
   let bar = row(8, (8, 12))?;
   bar.insert(
      &input(
         TAG_SOURCE_INPUT,
         &state.typed,
         "https://github.com/someone/their-plugins",
         false,
      )?,
      None,
   );
   let add = Node::create(TAG_SOURCE_ADD, &add_button(state))?;
   bar.insert(&add, None);
   body.insert(&bar, None);
   state.add = Some(add);
   if let Some(error) = &state.refusal {
      body.insert(&text(error, 14, 400, "text-feedback-critical")?, None);
   }

   body.insert(&heading("Where plugins come from", false)?, None);
   for (source, index) in state.sources.iter().zip(0_u32..) {
      let status = if !source.on {
         "off".to_owned()
      } else if source.loading {
         "loading".to_owned()
      } else if let Some(problem) = &source.problem {
         format!("failed: {problem}")
      } else if let Some(listings) = &source.listings {
         count(listings.len())
      } else {
         "not loaded".to_owned()
      };
      let failed = source.on && source.problem.is_some();
      let what = if repository(&source.url).is_some() {
         "A GitHub repo you added. Muffinshelf lists every plugin in its latest release's index."
      } else {
         "A plugin index you added."
      };
      let (whole, line) = list_row(&format!("{} (yours)", source_name(&source.url)), &[
         (what.to_owned(), "text-muted"),
         (
            format!("{} \u{b7} {status}", source.url),
            if failed {
               "text-feedback-critical"
            } else {
               "text-muted"
            },
         ),
      ])?;
      let again = if source.problem.is_some() {
         "Try again"
      } else {
         "Refresh"
      };
      let idle = !source.on || source.loading;
      line.insert(
         &button(TAG_REFRESH + index, again, ButtonStyle::Secondary, idle)?,
         None,
      );
      line.insert(
         &button(
            TAG_REMOVE_SOURCE + index,
            "Remove",
            ButtonStyle::Danger,
            false,
         )?,
         None,
      );
      line.insert(&switch(TAG_SOURCE_SWITCH + index, source.on)?, None);
      body.insert(&whole, None);
   }
   if state.sources.is_empty() {
      body.insert(&text("None yet.", 14, 400, "text-muted")?, None);
   }

   // The original takes a link to one plugin file as a source. A source here is
   // an index, so one file is installed on its own.
   body.insert(&heading("Install from a link", false)?, None);
   body.insert(
      &text(
         "A link to a plugin file (.wasm or .js) on GitHub, a raw file or a gist.",
         14,
         400,
         "text-muted",
      )?,
      None,
   );
   let bar = row(8, (8, 0))?;
   bar.insert(
      &input(
         TAG_LINK_INPUT,
         &state.link,
         "https://github.com/someone/repo/blob/main/plugin.wasm",
         false,
      )?,
      None,
   );
   bar.insert(
      &button(
         TAG_LINK_INSTALL,
         "Install",
         ButtonStyle::Primary,
         state.step.is_some(),
      )?,
      None,
   );
   body.insert(&bar, None);
   Ok(())
}

fn about(state: &State, body: &Node) -> Result<(), UiError> {
   let sections: [(&str, &[&str]); 3] = [
      ("What Muffinshelf does", &[
         "Muffinshelf is a plugin store for things Cindercord doesn't ship: the plugins your \
          sources list, and your own links. It also lists plugins made for phones only so you can \
          find them, even though those can't run here.",
      ]),
      ("How installing works", &[
         "Plugins are single .wasm or .js files. Muffinshelf saves the file and Cindercord starts \
          it. No rebuild or restart is needed.",
         "When a source lists a newer version of a plugin you have, its Install button turns into \
          Update.",
      ]),
      ("Before you install", &[
         "Plugins are code that runs inside your Discord. Only install ones from people you trust, \
          and check the Source button if you're unsure.",
      ]),
   ];
   let paragraph = |value: &str, color: &str| {
      let holder = Node::create_box(TAG_INERT, &BoxStyle {
         margin: (0, 8),
         ..plain_box()
      })?;
      holder.insert(&text(value, 14, 400, color)?, None);
      body.insert(&holder, None);
      Ok::<(), UiError>(())
   };
   for (index, (title, lines)) in sections.into_iter().enumerate() {
      if index == 2 {
         body.insert(&heading("Where everything comes from", false)?, None);
         for source in &state.sources {
            let line = format!("\u{2022} {}: {}", source_name(&source.url), source.url);
            body.insert(&text(&line, 14, 400, "text-default")?, None);
         }
         paragraph(
            "Downloads come straight from the sources above. Muffinshelf has no server of its own \
             and sends nothing anywhere else. You can turn any source off or add your own in the \
             Sources tab.",
            "text-muted",
         )?;
      }
      body.insert(&heading(title, index == 0)?, None);
      for line in lines {
         paragraph(line, "text-default")?;
      }
   }
   Ok(())
}

fn subtitle(state: &State) -> Label {
   let installable = state
      .sources
      .iter()
      .filter(|source| source.on)
      .flat_map(|source| source.listings.iter().flatten())
      .filter(|listing| !listing.elsewhere)
      .count();
   let words = if installable == 0 {
      "Plugins Cindercord doesn't ship".to_owned()
   } else {
      format!("{installable} plugins Cindercord doesn't ship")
   };
   label(&words, 14, 400, "text-subtle")
}

fn draw(state: &mut State) -> Result<Node, UiError> {
   let body = column(0)?;
   let tabs = Node::create_box(TAG_INERT, &BoxStyle {
      row: true,
      gap: 8,
      wrap: true,
      margin: (16, 12),
      ..plain_box()
   })?;
   for ((tab, label), tag) in TABS.iter().zip(TAG_TAB..) {
      let mut label = (*label).to_owned();
      if *tab == Tab::Installed && !state.owned.is_empty() {
         label.push_str(&format!(" ({})", state.owned.len()));
      }
      let style = if *tab == state.tab {
         ButtonStyle::Primary
      } else {
         ButtonStyle::Secondary
      };
      tabs.insert(&button(tag, &label, style, false)?, None);
   }
   body.insert(&tabs, None);
   if let Some(step) = &state.step {
      body.insert(&note("brand-500", step, None)?, None);
   }
   state.results = None;
   state.add = None;
   match state.tab {
      Tab::Browse => browse(state, &body)?,
      Tab::Installed => installed(state, &body)?,
      Tab::Sources => sources(state, &body)?,
      Tab::About => about(state, &body)?,
   }
   Ok(body)
}

/// Draws the open window again.
fn redraw() {
   STATE.with_borrow_mut(|state| {
      if state.page.is_none() {
         return;
      }
      let Ok(fresh) = draw(state) else {
         return;
      };
      let words = subtitle(state);
      if let Some(page) = state.page.as_mut() {
         let _ = page.subtitle.update_label(&words);
         page.scroll.remove(&page.body);
         page.scroll.insert(&fresh, None);
         page.body = fresh;
      }
   });
}

/// Draws the Browse cards again, leaving the search box as it is typed in.
fn redraw_results() {
   STATE.with_borrow_mut(|state| {
      let Some((holder, old)) = state.results.take() else {
         return;
      };
      match results(state) {
         Ok((list, drawn)) => {
            holder.remove(&old);
            holder.insert(&list, None);
            state.drawn = drawn;
            state.results = Some((holder, list));
         },
         Err(_) => state.results = Some((holder, old)),
      }
   });
}

fn refresh_owned() {
   match load_owned() {
      Ok(owned) => STATE.with_borrow_mut(|state| state.owned = owned),
      Err(err) => toast(&format!("Couldn't list your plugins: {err}")),
   }
}

fn open_shelf() -> Result<(), UiError> {
   refresh_owned();
   let sources = load_sources();
   let tag = STATE.with_borrow_mut(|state| {
      match sources {
         Ok(sources) => state.keep_sources(sources),
         Err(err) => toast(&format!("Couldn't list the sources: {err}")),
      }
      state.tab = Tab::Browse;
      state.focuses = true;
      state.query.clear();
      state.filter = None;
      state.kind = Listed::Runnable;
      state.limit = SHOWN;
      state.typed.clear();
      state.refusal = None;
      state.opened = (state.opened + 1) % PAGE_SPAN;
      TAG_PAGES + state.opened
   });
   let root = Node::create_box(tag, &plain_box())?;
   // The scroll area under it reaches both edges of the dialog and takes the
   // dialog's own padding along, so the head brings its own.
   let head = Node::create_box(TAG_INERT, &BoxStyle {
      gap: 4,
      padding: (24, 0),
      ..plain_box()
   })?;
   head.insert(&text("Muffinshelf", 20, 600, "text-strong")?, None);
   let words = STATE.with_borrow(subtitle);
   let subtitle = Node::create_label(TAG_INERT, &words)?;
   head.insert(&subtitle, None);
   root.insert(&head, None);
   let scroll = Node::create(
      TAG_INERT,
      &Component::Scroll(Scroll {
         // Past any window, so it takes all the room the dialog has.
         max_height: Some(2000),
         columns:    1,
      }),
   )?;
   let body = STATE.with_borrow_mut(draw)?;
   scroll.insert(&body, None);
   root.insert(&scroll, None);
   let footer = row(8, (0, 0))?;
   let old = STATE.with_borrow_mut(|state| state.page.take());
   drop(old);
   let shown = open_wide_dialog(
      &Dialog {
         // The title is the root's first child, whose count changes as the
         // sources load.
         title:    String::new(),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      Some(&footer),
   )?;
   STATE.with_borrow_mut(|state| {
      state.page = Some(Page {
         tag,
         _root: root,
         _footer: footer,
         scroll,
         subtitle,
         body,
         _shown: shown,
      });
   });
   load_all();
   Ok(())
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn search(query: String) {
   STATE.with_borrow_mut(|state| {
      state.query = query;
      state.limit = SHOWN;
   });
   redraw_results();
}

/// Shows `step` while a file is fetched, which holds everything else up.
async fn install_from(url: String, name: &str) -> Result<(), UiError> {
   STATE.with_borrow_mut(|state| state.step = Some(format!("Installing {name}...")));
   redraw();
   sleep(50).await;
   let answer = store("install-url", &format!("{{\"url\":{}}}", json_string(&url)));
   STATE.with_borrow_mut(|state| state.step = None);
   refresh_owned();
   answer.map(|_| ())
}

async fn install(card: usize) {
   let Some(listing) = STATE.with_borrow(|state| {
      state.drawn.get(card).filter(|_| state.step.is_none()).cloned()
   }) else {
      return;
   };
   match install_from(listing.url, &listing.name).await {
      // The host tells what failed and that it is installed.
      Ok(()) | Err(UiError::Failed) => {},
      Err(UiError::Refused) => toast("Muffinshelf can't install over itself"),
      Err(err) => {
         toast(&format!(
            "Couldn't install {}: {}",
            listing.name,
            surface_error(err)
         ))
      },
   }
   redraw();
}

async fn install_link() {
   let link = STATE.with_borrow(|state| state.link.trim().to_owned());
   if link.is_empty() || STATE.with_borrow(|state| state.step.is_some()) {
      return;
   }
   let name = link.rsplit('/').next().unwrap_or_default().to_owned();
   match install_from(link, &name).await {
      Ok(()) => STATE.with_borrow_mut(|state| state.link.clear()),
      Err(UiError::Failed) => {},
      Err(UiError::Invalid) => toast("That isn't a link Muffinshelf can install from"),
      Err(UiError::Refused) => toast("Muffinshelf can't install over itself"),
      Err(err) => toast(&format!("Couldn't install it: {}", surface_error(err))),
   }
   sync_sources();
   redraw();
}

/// Adds the typed source once something can be listed from it.
async fn add_source() {
   let typed = STATE.with_borrow_mut(|state| {
      let typed = state.typed.trim().to_owned();
      if state.checking || typed.is_empty() {
         return None;
      }
      state.checking = true;
      state.refusal = None;
      Some(typed)
   });
   let Some(typed) = typed else {
      return;
   };
   redraw();
   let refusal = try_add(&typed).await.err();
   STATE.with_borrow_mut(|state| {
      state.checking = false;
      if refusal.is_none() {
         state.typed.clear();
      }
      state.refusal = refusal;
   });
   sync_sources();
   redraw();
   load_all();
}

async fn try_add(typed: &str) -> Result<(), String> {
   let url = index_url(typed)?;
   if load_sources()?.iter().any(|source| source.url == url) {
      return Err("That source is already added.".to_owned());
   }
   if fetch_index(&url).await?.is_empty() {
      return Err("Nothing Muffinshelf can list was found there.".to_owned());
   }
   store(
      "add-repository",
      &format!("{{\"url\":{}}}", json_string(&url)),
   )
   .map(|_| ())
   .map_err(surface_error)
}

fn source_at(index: usize) -> Option<String> {
   STATE.with_borrow(|state| state.sources.get(index).map(|source| source.url.clone()))
}

/// Asks first, since Cindercord also updates plugins from the sources.
async fn remove_source(index: usize) {
   let Some(url) = source_at(index) else {
      return;
   };
   let body = "Plugins you installed from it stay installed, but stop getting updates.";
   if !confirm(format!("Remove {}?", source_name(&url)), body.to_owned()).await {
      return;
   }
   if let Err(err) = store(
      "remove-repository",
      &format!("{{\"url\":{}}}", json_string(&url)),
   ) {
      toast(&format!("Couldn't remove it: {}", surface_error(err)));
   }
   sync_sources();
   redraw();
}

fn switch_source(index: usize, on: bool) {
   STATE.with_borrow_mut(|state| {
      if let Some(source) = state.sources.get_mut(index) {
         source.on = on;
         if !on && state.filter.as_ref() == Some(&source.url) {
            state.filter = None;
         }
      }
      let off = state
         .sources
         .iter()
         .filter(|source| !source.on)
         .map(|source| json_string(&source.url))
         .collect::<Vec<_>>();
      if let Err(err) = storage::set(DISABLED, &format!("[{}]", off.join(","))) {
         write(Level::Warn, &format!("saving the sources: {}", err.name()));
      }
   });
   redraw();
   load_all();
}

async fn confirm(title: String, body: String) -> bool {
   let option = |label: &str, danger| {
      Choice {
         label: label.to_owned(),
         icon: None,
         danger,
      }
   };
   choose(Some(title), Some(body), vec![
      option("Remove", true),
      option("Cancel", false),
   ])
   .await
      == Some(0)
}

fn owned(index: usize) -> Option<Owned> {
   STATE.with_borrow(|state| state.owned.get(index).cloned())
}

fn toggle(index: usize, on: bool) {
   let Some(plugin) = owned(index) else {
      return;
   };
   let args = format!(
      "{{\"plugin\":{},\"enabled\":{on}}}",
      json_string(&plugin.name)
   );
   if let Err(err) = store("set-enabled", &args) {
      toast(&format!(
         "Couldn't switch {}: {}",
         plugin.title,
         surface_error(err)
      ));
   }
   refresh_owned();
   redraw();
}

async fn uninstall(index: usize) {
   let Some(plugin) = owned(index) else {
      return;
   };
   let body = "Muffinshelf stops it and deletes its file. Its saved settings are kept.";
   if !confirm(format!("Remove {}?", plugin.title), body.to_owned()).await {
      return;
   }
   if let Err(err) = store(
      "uninstall",
      &format!("{{\"plugin\":{}}}", json_string(&plugin.name)),
   ) {
      toast(&format!(
         "Couldn't remove {}: {}",
         plugin.title,
         surface_error(err)
      ));
   }
   refresh_owned();
   redraw();
}

fn open_plugin_settings(index: usize) {
   let Some(plugin) = owned(index) else {
      return;
   };
   if let Err(err) = store(
      "open-settings",
      &format!("{{\"plugin\":{}}}", json_string(&plugin.name)),
   ) {
      toast(&format!(
         "{}'s settings didn't open: {}",
         plugin.title,
         surface_error(err)
      ));
   }
}

fn open_source(card: usize) {
   let page = STATE.with_borrow(|state| homepage(&state.drawn.get(card)?.source));
   if let Some(page) = page
      && let Err(err) = open_url(&page)
   {
      write(Level::Warn, &format!("opening {page}: {}", err.name()));
   }
}

fn start_shelf() {
   if let Err(err) = open_shelf() {
      toast(&format!(
         "Couldn't open Muffinshelf: {}",
         surface_error(err)
      ));
   }
}

struct Muffinshelf;

#[sunbird_sdk::plugin(
   grants: [surfaces, plugins, http],
   platform: "desktop",
   description: "A plugin store for things Cindercord doesn't ship: plugins from the sources you add, and your own GitHub links.",
   version: "1.1.2",
   author: "Cindercord",
   min_sunbird: "2026.12.25.1200",
)]
impl Plugin for Muffinshelf {
   async fn init() -> Result<(), String> {
      settings::define(&[Spec {
         key:         "open".to_owned(),
         title:       "Open Muffinshelf".to_owned(),
         description: Some(
            "Muffinshelf can also be opened from the muffin button at the top of Discord. Its \
             \"How it works\" tab explains where every plugin comes from."
               .to_owned(),
         ),
         kind:        Kind::Button(None),
      }]);
      // Knowing which plugins exist decides what the store marks installed.
      let _ = all();
      let button = Node::create(
         TAG_HEADER,
         &Component::Button(Button {
            label:    "Muffinshelf".to_owned(),
            icon:     Some(Icon::Svg(MUFFIN.to_owned())),
            style:    ButtonStyle::Icon,
            active:   false,
            disabled: false,
         }),
      )?;
      let mounted = mount(Slot::HeaderActions.name(), &button)?;
      STATE.with_borrow_mut(|state| state.header = Some((button, mounted)));
      Ok(())
   }

   async fn deferred(tag: u32, id: u64) {
      if tag == DEFER_LOAD {
         load_source(id).await;
      }
   }

   async fn setting_pressed(key: String) {
      if key == "open" {
         start_shelf();
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      let at = |first: u32| (tag - first) as usize;
      match (tag, event) {
         (TAG_HEADER, Event::Press) => start_shelf(),
         (tag, Event::Press) if (TAG_TAB..TAG_TAB + TABS.len() as u32).contains(&tag) => {
            let tab = TABS[at(TAG_TAB)].0;
            STATE.with_borrow_mut(|state| {
               state.tab = tab;
               state.query.clear();
               state.filter = None;
               state.kind = Listed::Runnable;
               state.limit = SHOWN;
               state.refusal = None;
               state.focuses = tab == Tab::Browse;
            });
            if tab == Tab::Installed {
               refresh_owned();
            }
            redraw();
         },
         (TAG_FOLDER, Event::Press) => {
            if let Err(err) = store(PluginStoreOp::OpenFolder.name(), "{}") {
               toast(&format!("Couldn't open it: {}", surface_error(err)));
            }
         },
         (TAG_SEARCH, Event::Input(query) | Event::Submit(query)) => search(query),
         (TAG_SOURCE_FILTER, Event::Input(value)) => {
            STATE.with_borrow_mut(|state| {
               state.filter = (!value.is_empty()).then_some(value);
               state.limit = SHOWN;
            });
            redraw_results();
         },
         (TAG_KIND_FILTER, Event::Input(value)) => {
            STATE.with_borrow_mut(|state| {
               if let Some((kind, _)) = value.parse::<usize>().ok().and_then(|at| KINDS.get(at)) {
                  state.kind = *kind;
               }
               state.limit = SHOWN;
            });
            redraw_results();
         },
         (TAG_MORE, Event::Press) => {
            STATE.with_borrow_mut(|state| state.limit += SHOWN);
            redraw_results();
         },
         (TAG_SOURCE_INPUT, Event::Input(typed)) => {
            STATE.with_borrow_mut(|state| {
               state.typed = typed;
               if let Some(add) = &state.add {
                  let _ = add.update(&add_button(state));
               }
            });
         },
         (TAG_SOURCE_INPUT, Event::Submit(typed)) => {
            STATE.with_borrow_mut(|state| state.typed = typed);
            add_source().await;
         },
         (TAG_SOURCE_ADD, Event::Press) => add_source().await,
         (TAG_LINK_INPUT, Event::Input(link)) => STATE.with_borrow_mut(|state| state.link = link),
         (TAG_LINK_INPUT, Event::Submit(link)) => {
            STATE.with_borrow_mut(|state| state.link = link);
            install_link().await;
         },
         (TAG_LINK_INSTALL, Event::Press) => install_link().await,
         (TAG_INSTALL..TAG_HOMEPAGE, Event::Press) => install(at(TAG_INSTALL)).await,
         (TAG_HOMEPAGE..TAG_REMOVE_SOURCE, Event::Press) => open_source(at(TAG_HOMEPAGE)),
         (TAG_REMOVE_SOURCE..TAG_REFRESH, Event::Press) => {
            remove_source(at(TAG_REMOVE_SOURCE)).await;
         },
         (TAG_REFRESH..TAG_SOURCE_SWITCH, Event::Press) => {
            if let Some(url) = source_at(at(TAG_REFRESH)) {
               start_load(&url);
               redraw();
            }
         },
         (TAG_SOURCE_SWITCH..TAG_TOGGLE, Event::Toggled(on)) => {
            switch_source(at(TAG_SOURCE_SWITCH), on);
         },
         (TAG_TOGGLE..TAG_UNINSTALL, Event::Toggled(on)) => toggle(at(TAG_TOGGLE), on),
         (TAG_UNINSTALL..TAG_SETTINGS, Event::Press) => uninstall(at(TAG_UNINSTALL)).await,
         (TAG_SETTINGS.., Event::Press) => open_plugin_settings(at(TAG_SETTINGS)),
         (tag, Event::Dismissed) => {
            let old = STATE.with_borrow_mut(|state| {
               if state.page.as_ref().is_some_and(|page| page.tag == tag) {
                  state.results = None;
                  state.add = None;
                  state.page.take()
               } else {
                  None
               }
            });
            drop(old);
         },
         _ => {},
      }
   }
}
