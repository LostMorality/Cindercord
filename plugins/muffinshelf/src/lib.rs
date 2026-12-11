//! A plugin store: a muffin button in the channel header (and a button in its
//! settings) opens a page that lists what the added plugin repositories offer,
//! installs and removes plugins, manages the repositories, and installs from a
//! link, all through the `plugin-store` surface.

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   http::{
      Method,
      Request,
      fetch,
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
   surfaces::call,
   types::{
      Icon,
      Place,
   },
   ui::{
      Align,
      Badge,
      Button,
      ButtonStyle,
      Choice,
      Component,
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
      Toggle,
      UiError,
      choose,
      mount,
      open_page,
      toast,
   },
};
use sunbird_sdk::{
   Slot,
   Surface,
};

const MUFFIN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 2.5c-4.7 0-8.5 3.1-8.5 7 0 1.3 1 2.3 2.3 2.3h12.4c1.3 0 2.3-1 2.3-2.3 0-3.9-3.8-7-8.5-7Zm-3 4.3a1 1 0 1 1 0 2 1 1 0 0 1 0-2Zm6 0a1 1 0 1 1 0 2 1 1 0 0 1 0-2Zm-3-1.6a1 1 0 1 1 0 2 1 1 0 0 1 0-2Z"/><path d="M5.4 13.3h13.2l-1.4 7.1c-.1.6-.7 1.1-1.3 1.1H8.1c-.6 0-1.2-.5-1.3-1.1l-1.4-7.1Zm4.1 1.7.4 5h1.4l-.3-5H9.5Zm3.3 0-.3 5h1.4l.4-5h-1.5Z"/></svg>"#;

/// Indexes list a few dozen plugins, so anything far larger is a wrong link.
const INDEX_LIMIT: usize = 1 << 20;
/// Cards drawn at once; the search narrows the rest.
const SHOWN: usize = 60;

const TAG_INERT: u32 = 0;
const TAG_HEADER: u32 = 1;
const TAG_TAB: u32 = 10;
const TAG_SEARCH: u32 = 20;
const TAG_SOURCE_FILTER: u32 = 21;
const TAG_RELOAD: u32 = 22;
const TAG_SOURCE_INPUT: u32 = 30;
const TAG_SOURCE_ADD: u32 = 31;
const TAG_LINK_INPUT: u32 = 32;
const TAG_LINK_INSTALL: u32 = 33;
const TAG_PAGES: u32 = 100;
const PAGE_SPAN: u32 = 800;
const TAG_INSTALL: u32 = 1_000;
const TAG_REMOVE_SOURCE: u32 = 20_000;
const TAG_TOGGLE: u32 = 30_000;
const TAG_UNINSTALL: u32 = 40_000;
const TAG_SETTINGS: u32 = 50_000;
const SPAN: u32 = 10_000;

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

/// A plugin a repository lists.
#[derive(Clone)]
struct Listing {
   name:        String,
   description: String,
   warning:     Option<String>,
   url:         String,
   source:      usize,
   /// Built for another platform (mobile), so it can't run here.
   elsewhere:   bool,
}

#[derive(Clone)]
struct Source {
   url:     String,
   label:   String,
   problem: Option<String>,
}

/// An installed plugin.
#[derive(Clone)]
struct Owned {
   name:     String,
   title:    String,
   enabled:  bool,
   state:    String,
   error:    Option<String>,
   kind:     String,
   settings: bool,
}

struct Page {
   tag:    u32,
   root:   Node,
   body:   Node,
   _shown: Mounted,
}

struct State {
   header:   Option<(Node, Mounted)>,
   page:     Option<Page>,
   opened:   u32,
   tab:      Tab,
   query:    String,
   /// Index into `sources`, or every source.
   filter:   Option<usize>,
   sources:  Vec<Source>,
   listings: Vec<Listing>,
   loaded:   bool,
   /// Listings drawn on the Browse tab, by card.
   drawn:    Vec<usize>,
   owned:    Vec<Owned>,
   /// Text typed into the Sources and link boxes.
   typed:    String,
   link:     String,
   /// Whether something was installed or removed since Discord started.
   changed:  bool,
   /// The Browse result list, swapped as the search is typed.
   results:  Option<(Node, Node)>,
}

impl Default for State {
   fn default() -> Self {
      Self {
         header:   None,
         page:     None,
         opened:   0,
         tab:      Tab::Browse,
         query:    String::new(),
         filter:   None,
         sources:  Vec::new(),
         listings: Vec::new(),
         loaded:   false,
         drawn:    Vec::new(),
         owned:    Vec::new(),
         typed:    String::new(),
         link:     String::new(),
         changed:  false,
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
   Ok(list
      .items()
      .into_iter()
      .filter_map(|item| {
         let url = text_of(&item, "url")?;
         Some(Source {
            label: text_of(&item, "label").unwrap_or_else(|| url.clone()),
            url,
            problem: None,
         })
      })
      .collect())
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

fn parse_index(index: &str, source: usize, body: &[u8]) -> Result<Vec<Listing>, String> {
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
         warning: text_of(&item, "warning"),
         url,
         source,
         elsewhere: elsewhere(item.get("platform")),
         name,
      });
   }
   Ok(listed)
}

async fn fetch_index(url: &str, source: usize) -> Result<Vec<Listing>, String> {
   let response = fetch(Request {
      method:  Method::Get,
      url:     url.to_owned(),
      headers: vec![("accept".to_owned(), "application/json".to_owned())],
      body:    None,
   })
   .await
   .map_err(|err| format!("{err:?}"))?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   parse_index(url, source, &response.body)
}

/// Reads every source's index again.
async fn reload() {
   let mut sources = match load_sources() {
      Ok(sources) => sources,
      Err(err) => {
         toast(&format!("Couldn't list the sources: {err}"));
         Vec::new()
      },
   };
   let mut listings = Vec::new();
   for (index, source) in sources.iter_mut().enumerate() {
      match fetch_index(&source.url, index).await {
         Ok(found) => listings.extend(found),
         Err(err) => {
            write(Level::Warn, &format!("reading {}: {err}", source.url));
            source.problem = Some(err);
         },
      }
   }
   listings.sort_by_key(|listing| listing.name.to_lowercase());
   STATE.with_borrow_mut(|state| {
      if state.filter.is_some_and(|filter| filter >= sources.len()) {
         state.filter = None;
      }
      state.sources = sources;
      state.listings = listings;
      state.loaded = true;
   });
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn column(gap: Space) -> Result<Node, UiError> {
   Node::create(TAG_INERT, &Component::Column(stack(gap, Align::Stretch)))
}

fn row() -> Result<Node, UiError> {
   Node::create(TAG_INERT, &Component::Row(stack(Space::Sm, Align::Center)))
}

fn text(value: impl Into<String>, style: TextStyle) -> Result<Node, UiError> {
   Node::create(
      TAG_INERT,
      &Component::Text(Text {
         value: value.into(),
         style,
         color: None,
      }),
   )
}

fn button(tag: u32, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled: false,
      }),
   )
}

fn input(tag: u32, initial: &str, placeholder: &str, style: InputStyle) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Input(Input {
         initial: initial.to_owned(),
         placeholder: placeholder.to_owned(),
         style,
         multiline: false,
      }),
   )
}

fn stem(name: &str) -> String {
   let lower = name.trim().to_ascii_lowercase();
   lower
      .strip_suffix(".wasm")
      .or_else(|| lower.strip_suffix(".js"))
      .unwrap_or(&lower)
      .to_owned()
}

fn matches(listing: &Listing, source: &str, query: &str) -> bool {
   query.is_empty()
      || listing.name.to_lowercase().contains(query)
      || listing.description.to_lowercase().contains(query)
      || source.to_lowercase().contains(query)
}

/// The Browse cards for the current search, and which listing each card is.
fn results(state: &State) -> Result<(Node, Vec<usize>), UiError> {
   let list = column(Space::Md)?;
   let query = state.query.trim().to_lowercase();
   let installed = state
      .owned
      .iter()
      .map(|plugin| stem(&plugin.name))
      .collect::<Vec<_>>();
   let mut drawn = Vec::new();
   let mut more = 0;
   for (index, listing) in state.listings.iter().enumerate() {
      if state.filter.is_some_and(|filter| filter != listing.source) {
         continue;
      }
      let source = state
         .sources
         .get(listing.source)
         .map_or("", |source| source.label.as_str());
      if !matches(listing, source, &query) {
         continue;
      }
      if drawn.len() >= SHOWN {
         more += 1;
         continue;
      }
      let card = column(Space::Xs)?;
      let head = row()?;
      head.insert(&text(listing.name.clone(), TextStyle::Label)?, None);
      let have = installed.contains(&stem(&listing.name));
      if have {
         head.insert(
            &Node::create_badge(TAG_INERT, &Badge {
               text:  "Installed".to_owned(),
               color: None,
            })?,
            None,
         );
      } else if listing.elsewhere {
         head.insert(&text("Can't run here", TextStyle::Muted)?, None);
      } else {
         let tag = TAG_INSTALL + u32::try_from(drawn.len()).unwrap_or(0);
         head.insert(&button(tag, "Install", ButtonStyle::Primary)?, None);
      }
      card.insert(&head, None);
      if !listing.description.is_empty() {
         card.insert(&text(listing.description.clone(), TextStyle::Body)?, None);
      }
      if let Some(warning) = &listing.warning {
         card.insert(
            &text(format!("Warning: {warning}"), TextStyle::Muted)?,
            None,
         );
      }
      card.insert(&text(format!("From {source}"), TextStyle::Muted)?, None);
      list.insert(&card, None);
      drawn.push(index);
   }
   if drawn.is_empty() {
      let empty = if !state.loaded {
         "Loading the sources..."
      } else if state.sources.is_empty() {
         "No sources yet. Add one on the Sources tab."
      } else if state.listings.is_empty() {
         "The sources list no plugins right now."
      } else {
         "Nothing matches that."
      };
      list.insert(&text(empty, TextStyle::Muted)?, None);
   } else if more > 0 {
      list.insert(
         &text(
            format!("{more} more. Search to narrow it down."),
            TextStyle::Muted,
         )?,
         None,
      );
   }
   Ok((list, drawn))
}

fn browse(state: &mut State, body: &Node) -> Result<(), UiError> {
   let bar = row()?;
   bar.insert(
      &input(
         TAG_SEARCH,
         &state.query,
         "Search plugins, descriptions and authors",
         InputStyle::Search,
      )?,
      None,
   );
   let mut entries = vec![SelectEntry {
      value: String::new(),
      label: "All sources".to_owned(),
   }];
   entries.extend(state.sources.iter().enumerate().map(|(index, source)| {
      SelectEntry {
         value: index.to_string(),
         label: source.label.clone(),
      }
   }));
   bar.insert(
      &Node::create_select(TAG_SOURCE_FILTER, &Select {
         entries,
         selected: Some(
            state
               .filter
               .map(|filter| filter.to_string())
               .unwrap_or_default(),
         ),
      })?,
      None,
   );
   bar.insert(&button(TAG_RELOAD, "Reload", ButtonStyle::Secondary)?, None);
   body.insert(&bar, None);
   for source in &state.sources {
      if let Some(problem) = &source.problem {
         body.insert(
            &text(
               format!("Couldn't read {}: {problem}", source.label),
               TextStyle::Muted,
            )?,
            None,
         );
      }
   }
   let holder = column(Space::None)?;
   let (list, drawn) = results(state)?;
   holder.insert(&list, None);
   body.insert(&holder, None);
   state.drawn = drawn;
   state.results = Some((holder, list));
   Ok(())
}

fn installed(state: &State, body: &Node) -> Result<(), UiError> {
   body.insert(&text("Installed plugins", TextStyle::Heading)?, None);
   let me = env!("CARGO_PKG_NAME");
   for (index, plugin) in state.owned.iter().enumerate() {
      let index = u32::try_from(index).unwrap_or(0);
      let card = column(Space::Xs)?;
      let head = row()?;
      if plugin.state != "unsupported" && plugin.name != me {
         head.insert(
            &Node::create(
               TAG_TOGGLE + index,
               &Component::Toggle(Toggle {
                  label: String::new(),
                  on:    plugin.enabled,
               }),
            )?,
            None,
         );
      }
      head.insert(&text(plugin.title.clone(), TextStyle::Label)?, None);
      let kind = match plugin.kind.as_str() {
         "wasm" => "Cindercord",
         "js" => "JavaScript",
         "equicord" => "Equicord",
         _ => "",
      };
      if !kind.is_empty() {
         head.insert(
            &Node::create_badge(TAG_INERT, &Badge {
               text:  kind.to_owned(),
               color: None,
            })?,
            None,
         );
      }
      if plugin.settings {
         head.insert(
            &button(TAG_SETTINGS + index, "Settings", ButtonStyle::Ghost)?,
            None,
         );
      }
      if plugin.name != me && plugin.kind != "equicord" {
         head.insert(
            &button(TAG_UNINSTALL + index, "Remove", ButtonStyle::Danger)?,
            None,
         );
      }
      card.insert(&head, None);
      match plugin.state.as_str() {
         "failed" => {
            let why = plugin
               .error
               .clone()
               .unwrap_or_else(|| "see the log".to_owned());
            card.insert(
               &text(format!("Didn't start: {why}"), TextStyle::Muted)?,
               None,
            );
         },
         "unsupported" => {
            card.insert(
               &text("Can't run on this platform.", TextStyle::Muted)?,
               None,
            )
         },
         _ => {},
      }
      body.insert(&card, None);
   }
   if state.owned.is_empty() {
      body.insert(&text("None yet.", TextStyle::Muted)?, None);
   }
   Ok(())
}

fn sources(state: &State, body: &Node) -> Result<(), UiError> {
   body.insert(&text("Add your own source", TextStyle::Heading)?, None);
   body.insert(
      &text(
         "A GitHub repository that publishes a plugin index (owner/repo or its link), or an https \
          link to the index itself.",
         TextStyle::Muted,
      )?,
      None,
   );
   let add = row()?;
   add.insert(
      &input(
         TAG_SOURCE_INPUT,
         &state.typed,
         "https://github.com/someone/their-plugins",
         InputStyle::Plain,
      )?,
      None,
   );
   add.insert(&button(TAG_SOURCE_ADD, "Add", ButtonStyle::Primary)?, None);
   body.insert(&add, None);

   body.insert(&text("Where plugins come from", TextStyle::Heading)?, None);
   for (index, source) in state.sources.iter().enumerate() {
      let line = row()?;
      line.insert(&text(source.label.clone(), TextStyle::Body)?, None);
      if let Some(problem) = &source.problem {
         line.insert(&text(format!("({problem})"), TextStyle::Muted)?, None);
      }
      let tag = TAG_REMOVE_SOURCE + u32::try_from(index).unwrap_or(0);
      line.insert(&button(tag, "Remove", ButtonStyle::Ghost)?, None);
      body.insert(&line, None);
   }
   if state.sources.is_empty() {
      body.insert(&text("None yet.", TextStyle::Muted)?, None);
   }

   body.insert(&Node::create(TAG_INERT, &Component::Divider)?, None);
   body.insert(&text("Install from a link", TextStyle::Heading)?, None);
   body.insert(
      &text(
         "A link to a plugin file (.wasm or .js) on GitHub, a raw file or a gist. A repository \
          link adds it as a source.",
         TextStyle::Muted,
      )?,
      None,
   );
   let link = row()?;
   link.insert(
      &input(
         TAG_LINK_INPUT,
         &state.link,
         "https://github.com/someone/repo/blob/main/plugin.wasm",
         InputStyle::Plain,
      )?,
      None,
   );
   link.insert(
      &button(TAG_LINK_INSTALL, "Install", ButtonStyle::Primary)?,
      None,
   );
   body.insert(&link, None);
   Ok(())
}

fn about(body: &Node) -> Result<(), UiError> {
   let sections: [(&str, &[&str]); 4] = [
      ("What Muffinshelf does", &[
         "Muffinshelf is a store for plugins Cindercord doesn't ship: plugins your sources list, \
          and your own links.",
         "Browse shows what every source lists. Installed shows what you have, where you can \
          switch plugins on and off or remove them. Sources is where you add and remove sources.",
      ]),
      ("How installing works", &[
         "A plugin is a single file. Muffinshelf downloads it from the link its source gives and \
          adds it to your plugins; it starts right away.",
         "Plugins installed from a source are updated by Cordmuffin Updater when the source ships \
          a new build.",
      ]),
      ("Where everything comes from", &["Each source is a plugin \
                                         index: a list of \
                                         plugins with a name, a \
                                         description and a \
                                         download link. Only \
                                         https links are used."]),
      ("Before you install", &["Plugins from other people run \
                                inside Discord with the \
                                permissions they ask for. \
                                Install only from sources you \
                                trust, and read a plugin's \
                                warning when it has one."]),
   ];
   for (heading, lines) in sections {
      body.insert(&text(heading, TextStyle::Heading)?, None);
      for line in lines {
         body.insert(&text(*line, TextStyle::Body)?, None);
      }
   }
   Ok(())
}

fn draw(state: &mut State) -> Result<Node, UiError> {
   let body = column(Space::Md)?;
   let tabs = row()?;
   for (index, (tab, label)) in TABS.iter().enumerate() {
      tabs.insert(
         &Node::create(
            TAG_TAB + u32::try_from(index).unwrap_or(0),
            &Component::Button(Button {
               label:    (*label).to_owned(),
               icon:     None,
               style:    ButtonStyle::Pill,
               active:   *tab == state.tab,
               disabled: false,
            }),
         )?,
         None,
      );
   }
   body.insert(&tabs, None);
   if state.changed {
      body.insert(
         &text(
            "Plugins were installed or removed. Most start and stop right away; restart Discord \
             if one doesn't.",
            TextStyle::Muted,
         )?,
         None,
      );
   }
   state.results = None;
   match state.tab {
      Tab::Browse => browse(state, &body)?,
      Tab::Installed => installed(state, &body)?,
      Tab::Sources => sources(state, &body)?,
      Tab::About => about(&body)?,
   }
   Ok(body)
}

/// Draws the open page again.
fn redraw() {
   STATE.with_borrow_mut(|state| {
      if state.page.is_none() {
         return;
      }
      let Ok(fresh) = draw(state) else {
         return;
      };
      if let Some(page) = state.page.as_mut() {
         page.root.remove(&page.body);
         page.root.insert(&fresh, None);
         page.body = fresh;
      }
   });
}

fn refresh_owned() {
   match load_owned() {
      Ok(owned) => STATE.with_borrow_mut(|state| state.owned = owned),
      Err(err) => toast(&format!("Couldn't list your plugins: {err}")),
   }
}

async fn open_shelf() -> Result<(), UiError> {
   refresh_owned();
   let tag = STATE.with_borrow_mut(|state| {
      state.opened = (state.opened + 1) % PAGE_SPAN;
      TAG_PAGES + state.opened
   });
   let root = Node::create(tag, &Component::Column(stack(Space::None, Align::Stretch)))?;
   let body = STATE.with_borrow_mut(draw)?;
   root.insert(&body, None);
   let old = STATE.with_borrow_mut(|state| state.page.take());
   drop(old);
   let shown = open_page("Muffinshelf", &root)?;
   STATE.with_borrow_mut(|state| {
      state.page = Some(Page {
         tag,
         root,
         body,
         _shown: shown,
      });
   });
   reload().await;
   redraw();
   Ok(())
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn search(query: String) {
   STATE.with_borrow_mut(|state| {
      state.query = query;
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

fn install(card: usize) {
   let Some(listing) = STATE.with_borrow(|state| {
      let index = *state.drawn.get(card)?;
      state.listings.get(index).cloned()
   }) else {
      return;
   };
   match store(
      "install-url",
      &format!("{{\"url\":{}}}", json_string(&listing.url)),
   ) {
      Ok(_) => {
         STATE.with_borrow_mut(|state| state.changed = true);
         refresh_owned();
         redraw();
      },
      Err(UiError::Refused) => toast("Muffinshelf can't install over itself"),
      Err(err) => {
         toast(&format!(
            "Couldn't install {}: {}",
            listing.name,
            surface_error(err)
         ))
      },
   }
}

async fn add_source() {
   let typed = STATE.with_borrow(|state| state.typed.trim().to_owned());
   if typed.is_empty() {
      toast("Paste a GitHub repository or an index link first");
      return;
   }
   let before = load_sources().unwrap_or_default();
   match store(
      "add-repository",
      &format!("{{\"url\":{}}}", json_string(&typed)),
   ) {
      Ok(answer) => {
         let url = text_of(&answer, "repository").unwrap_or_default();
         if !url.is_empty() && before.iter().any(|source| source.url == url) {
            toast("That source is already added.");
            return;
         }
         if !url.is_empty() && fetch_index(&url, 0).await.is_err() {
            toast("Nothing Muffinshelf can list was found there.");
         }
         STATE.with_borrow_mut(|state| state.typed.clear());
         reload().await;
         redraw();
      },
      Err(UiError::Invalid) => toast("Nothing Muffinshelf can list was found there."),
      Err(err) => toast(&format!("Couldn't add it: {}", surface_error(err))),
   }
}

async fn remove_source(index: usize) {
   let Some(source) = STATE.with_borrow(|state| state.sources.get(index).cloned()) else {
      return;
   };
   let picked = choose(
      Some(format!("Remove {}?", source.label)),
      Some("Plugins you installed from it stay installed, but stop getting updates.".to_owned()),
      vec![
         Choice {
            label:  "Remove".to_owned(),
            icon:   None,
            danger: true,
         },
         Choice {
            label:  "Cancel".to_owned(),
            icon:   None,
            danger: false,
         },
      ],
   )
   .await;
   if picked != Some(0) {
      return;
   }
   if let Err(err) = store(
      "remove-repository",
      &format!("{{\"url\":{}}}", json_string(&source.url)),
   ) {
      toast(&format!("Couldn't remove it: {}", surface_error(err)));
      return;
   }
   reload().await;
   redraw();
}

fn install_link() {
   let link = STATE.with_borrow(|state| state.link.trim().to_owned());
   if link.is_empty() {
      toast("Paste a link first");
      return;
   }
   match store(
      "install-url",
      &format!("{{\"url\":{}}}", json_string(&link)),
   ) {
      Ok(_) => {
         STATE.with_borrow_mut(|state| {
            state.link.clear();
            state.changed = true;
         });
         refresh_owned();
         redraw();
      },
      Err(UiError::Invalid) => toast("That isn't a link Muffinshelf can install from"),
      Err(UiError::Refused) => toast("Muffinshelf can't install over itself"),
      Err(err) => toast(&format!("Couldn't install it: {}", surface_error(err))),
   }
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
   let picked = choose(
      Some(format!("Remove {}?", plugin.title)),
      Some("Its file is deleted. You can install it again later.".to_owned()),
      vec![
         Choice {
            label:  "Remove".to_owned(),
            icon:   None,
            danger: true,
         },
         Choice {
            label:  "Cancel".to_owned(),
            icon:   None,
            danger: false,
         },
      ],
   )
   .await;
   if picked != Some(0) {
      return;
   }
   match store(
      "uninstall",
      &format!("{{\"plugin\":{}}}", json_string(&plugin.name)),
   ) {
      Ok(_) => {
         toast(&format!("Removed {}", plugin.title));
         STATE.with_borrow_mut(|state| state.changed = true);
      },
      Err(err) => {
         toast(&format!(
            "Couldn't remove {}: {}",
            plugin.title,
            surface_error(err)
         ))
      },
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
         "Couldn't open its settings ({}). Open Cindercord's Plugins tab once, then try again",
         surface_error(err)
      ));
   }
}

struct Muffinshelf;

#[sunbird_sdk::plugin(
   grants: [surfaces, plugins, http],
   platform: "desktop",
   description: "A plugin store for things Cindercord doesn't ship: plugins from the sources you add, and your own GitHub links",
   version: "1.0.0",
   author: "Cindercord",
)]
impl Plugin for Muffinshelf {
   async fn init() -> Result<(), String> {
      settings::define(&[Spec {
         key:         "open".to_owned(),
         title:       "Open Muffinshelf".to_owned(),
         description: Some(
            "Muffinshelf also opens from the muffin button at the top of Discord. Its How it \
             works tab explains where every plugin comes from."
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

   async fn setting_pressed(key: String) {
      if key == "open"
         && let Err(err) = open_shelf().await
      {
         toast(&format!(
            "Couldn't open Muffinshelf: {}",
            surface_error(err)
         ));
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_HEADER, Event::Press) => {
            if let Err(err) = open_shelf().await {
               toast(&format!(
                  "Couldn't open Muffinshelf: {}",
                  surface_error(err)
               ));
            }
         },
         (tag, Event::Press) if (TAG_TAB..TAG_TAB + TABS.len() as u32).contains(&tag) => {
            let tab = TABS[(tag - TAG_TAB) as usize].0;
            STATE.with_borrow_mut(|state| state.tab = tab);
            if tab == Tab::Installed {
               refresh_owned();
            }
            redraw();
         },
         (TAG_SEARCH, Event::Input(query) | Event::Submit(query)) => search(query),
         (TAG_SOURCE_FILTER, Event::Input(value)) => {
            STATE.with_borrow_mut(|state| state.filter = value.parse().ok());
            redraw();
         },
         (TAG_RELOAD, Event::Press) => {
            STATE.with_borrow_mut(|state| state.loaded = false);
            redraw();
            reload().await;
            redraw();
         },
         (TAG_SOURCE_INPUT, Event::Input(typed)) => {
            STATE.with_borrow_mut(|state| state.typed = typed)
         },
         (TAG_SOURCE_INPUT, Event::Submit(typed)) => {
            STATE.with_borrow_mut(|state| state.typed = typed);
            add_source().await;
         },
         (TAG_SOURCE_ADD, Event::Press) => add_source().await,
         (TAG_LINK_INPUT, Event::Input(link)) => STATE.with_borrow_mut(|state| state.link = link),
         (TAG_LINK_INPUT, Event::Submit(link)) => {
            STATE.with_borrow_mut(|state| state.link = link);
            install_link();
         },
         (TAG_LINK_INSTALL, Event::Press) => install_link(),
         (tag, Event::Press) if (TAG_INSTALL..TAG_INSTALL + SPAN).contains(&tag) => {
            install((tag - TAG_INSTALL) as usize);
         },
         (tag, Event::Press) if (TAG_REMOVE_SOURCE..TAG_REMOVE_SOURCE + SPAN).contains(&tag) => {
            remove_source((tag - TAG_REMOVE_SOURCE) as usize).await;
         },
         (tag, Event::Toggled(on)) if (TAG_TOGGLE..TAG_TOGGLE + SPAN).contains(&tag) => {
            toggle((tag - TAG_TOGGLE) as usize, on);
         },
         (tag, Event::Press) if (TAG_UNINSTALL..TAG_UNINSTALL + SPAN).contains(&tag) => {
            uninstall((tag - TAG_UNINSTALL) as usize).await;
         },
         (tag, Event::Press) if (TAG_SETTINGS..TAG_SETTINGS + SPAN).contains(&tag) => {
            open_plugin_settings((tag - TAG_SETTINGS) as usize);
         },
         (tag, Event::Dismissed) => {
            let old = STATE.with_borrow_mut(|state| {
               if state.page.as_ref().is_some_and(|page| page.tag == tag) {
                  state.results = None;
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
