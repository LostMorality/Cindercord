//! The cloner's window: picking emojis, picking where they go, and the clone
//! as it runs.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::{
      HashMap,
      HashSet,
      VecDeque,
   },
   rc::Rc,
};

use sunbird_sdk::{
   BackdropOp,
   Surface,
   ToastKind,
   USER_SETTINGS,
};

use crate::{
   DEFAULT_SERVER_NAME,
   GlassMode,
   Item,
   JOB,
   Job,
   JobPlan,
   LogEntry,
   NEW_GUILD_SLOTS,
   Options,
   OptionsKey,
   Outcome,
   PERM_ADMINISTRATOR,
   PERM_CREATE_GUILD_EXPRESSIONS,
   Status,
   Sticker,
   Target,
   Call,
   additional_emoji,
   api,
   cancel_job,
   emoji_item,
   emoji_slots,
   exports::sunbird::plugin::ui_handler::Event,
   has_feature,
   job_running,
   sanitize_server_name,
   show_toast,
   start_job,
   sticker_item,
   sunbird::plugin::{
      host::now,
      json::{
         Kind,
         Value as Json,
      },
      log::{
         Level,
         write,
      },
      settings::{
         self,
         Value as Setting,
      },
      stores::{
         Cell as Stored,
         Rows,
         sql,
      },
      surfaces::call,
      types::Icon,
      ui::{
         Align,
         BoxHover,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Dialog,
         DialogSize,
         Image,
         Input,
         InputStyle,
         Justify,
         Label,
         Mounted,
         Node,
         Progress,
         Scroll,
         Space,
         Stack,
         Toggle,
         UiError,
         keys_held,
         open_url,
         open_wide_dialog,
      },
   },
};

const TAG_INERT: u32 = 100;
const TAG_SEARCH: u32 = 101;
const TAG_DEST_SEARCH: u32 = 102;
const TAG_NEW_NAME: u32 = 103;
const TAG_EXTRA_NAME: u32 = 104;
const TAG_SKIP: u32 = 105;
const TAG_OVERFLOW: u32 = 106;
/// Tags from here on are handed out once each, so a press on something drawn
/// over since finds nothing.
const FIRST_TAG: u32 = 1000;

/// The group of emojis from servers the account is not in.
const EXTRAS: u64 = 0;
const EXTRAS_NAME: &str = "Other Servers";

/// Static, animated and sticker counts.
type Counts = [u32; 3];
const SLOT_LABELS: [&str; 3] = ["Static", "Animated", "Stickers"];

/// The body is 620 pixels tall at most, as the original's.
const LIST_HEIGHT: u32 = 484;
const LIST_LEAST: u32 = 224;
const DEST_LIST_HEIGHT: u32 = 570;
const SIDE_HEIGHT: u32 = 620;
const LOG_HEIGHT: u32 = 400;

/// How many tiles are drawn before the rest of the servers are folded until
/// they are pressed. Every one is laid out on each frame, so not all of the
/// account's at once.
const DRAWN_TILES: usize = 300;
const MAX_RENDERED_LOG: usize = 300;

const MAX_NAME: usize = 100;
const MAX_EXTRA_NAME: usize = 95;

const BRAND: &str = "background-brand";
/// Behind what is picked, as a theme's own color takes no transparency.
const PICKED: &str = "background-modifier-selected";
const TEXT: &str = "text-default";
const MUTED: &str = "text-muted";
const HEADER: &str = "header-secondary";
const GREEN: &str = "#23a55a";
const YELLOW: &str = "#f0b232";
const RED: &str = "#f23f43";

const SEARCH_ICON: &str = r#"<svg width="18" height="18" viewBox="0 0 24 24"><path fill-rule="evenodd" d="M15.62 17.03a9 9 0 1 1 1.41-1.41l4.68 4.67a1 1 0 0 1-1.42 1.42l-4.67-4.68ZM17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0Z" clip-rule="evenodd"/></svg>"#;
const CLOSE_ICON: &str = r#"<svg width="16" height="16" viewBox="0 0 24 24"><path d="M17.3 18.7a1 1 0 0 0 1.4-1.4L13.42 12l5.3-5.3a1 1 0 0 0-1.42-1.4L12 10.58l-5.3-5.3a1 1 0 0 0-1.4 1.42L10.58 12l-5.3 5.3a1 1 0 1 0 1.42 1.4L12 13.42l5.3 5.3Z"/></svg>"#;
const OPEN_ICON: &str = r#"<svg width="16" height="16" viewBox="0 0 24 24"><path d="M5.3 9.3a1 1 0 0 1 1.4 0l5.3 5.29 5.3-5.3a1 1 0 1 1 1.4 1.42l-6 6a1 1 0 0 1-1.4 0l-6-6a1 1 0 0 1 0-1.42Z"/></svg>"#;
const SHUT_ICON: &str = r#"<svg width="16" height="16" viewBox="0 0 24 24"><path transform="rotate(-90 12 12)" d="M5.3 9.3a1 1 0 0 1 1.4 0l5.3 5.29 5.3-5.3a1 1 0 1 1 1.4 1.42l-6 6a1 1 0 0 1-1.4 0l-6-6a1 1 0 0 1 0-1.42Z"/></svg>"#;
const PLUS_ICON: &str = r##"<svg width="24" height="24" viewBox="0 0 24 24"><path fill="#23a55a" d="M13 5a1 1 0 1 0-2 0v6H5a1 1 0 1 0 0 2h6v6a1 1 0 1 0 2 0v-6h6a1 1 0 1 0 0-2h-6V5Z"/></svg>"##;
const GLOBE_ICON: &str = r#"<svg width="20" height="20" viewBox="0 0 24 24"><path fill-rule="evenodd" d="M12 23a11 11 0 1 0 0-22 11 11 0 0 0 0 22Zm-1.99-2.12A9 9 0 0 1 3.06 13h3.97c.12 2.95.98 5.71 2.98 7.88ZM9.03 13h5.94c-.14 2.61-1.03 4.94-2.97 6.8-1.94-1.86-2.83-4.19-2.97-6.8Zm5.94-2H9.03c.14-2.61 1.03-4.94 2.97-6.8 1.94 1.86 2.83 4.19 2.97 6.8Zm2 2c-.12 2.95-.98 5.71-2.98 7.88A9 9 0 0 0 20.94 13h-3.97Zm3.97-2h-3.97c-.12-2.95-.98-5.71-2.98-7.88A9 9 0 0 1 20.94 11ZM7.03 11c.12-2.95.98-5.71 2.98-7.88A9 9 0 0 0 3.06 11h3.97Z" clip-rule="evenodd"/></svg>"#;

type Drawn<T = Node> = Result<T, UiError>;

/// What the window opens on.
pub enum Start {
   Pick(u64),
   Everything(u64),
   Message {
      items: Vec<Item>,
      /// Pick more to go with them, rather than where they go.
      pick:  bool,
   },
   Progress,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
   Pick,
   Destination,
   Progress,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
   Emoji,
   Stickers,
}

impl Tab {
   const fn noun(self) -> &'static str {
      match self {
         Self::Emoji => "emojis",
         Self::Stickers => "stickers",
      }
   }

   const fn placeholder(self) -> &'static str {
      match self {
         Self::Emoji => "Find the perfect emoji",
         Self::Stickers => "Find the perfect sticker",
      }
   }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
   All,
   Static,
   Animated,
}

/// The parts of the window that are drawn again on their own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Region {
   Head,
   Rail,
   List,
   Inspector,
   Side,
   Chips,
   Footer,
}

#[derive(Clone, Copy)]
enum Press {
   Tab(Tab),
   Filter(Filter),
   ClearSearch,
   SelectShown,
   Jump(u64),
   Collapse(u64),
   Expand(u64),
   SelectSection(u64),
   Load(u64),
   Tile { group: usize, index: usize },
   ClearSelection,
   Close,
   Next,
   Back,
   Start,
   CancelClone,
   Restart,
   PickNew,
   PickServer(u64),
   Skip,
   Overflow,
   GoTo(u64),
}

struct Colors {
   bg:       &'static str,
   rail:     &'static str,
   input:    &'static str,
   border:   &'static str,
   hover:    &'static str,
   selected: &'static str,
}

const SOLID: Colors = Colors {
   bg:       "background-base-low",
   rail:     "background-base-lower",
   input:    "background-base-lowest",
   border:   "border-subtle",
   hover:    "background-modifier-hover",
   selected: "background-modifier-selected",
};

const GLASS: Colors = Colors {
   bg:       "#00000038",
   rail:     "#0000004d",
   input:    "#00000052",
   border:   "#ffffff1a",
   hover:    "#ffffff14",
   selected: "#ffffff24",
};

const GLASS_LIGHT: Colors = Colors {
   bg:       "#ffffff4d",
   rail:     "#ffffff66",
   input:    "#ffffff80",
   border:   "#0000001a",
   hover:    "#0000000f",
   selected: "#0000001f",
};

#[derive(Clone, Copy)]
struct Slots {
   used: Counts,
   max:  Counts,
}

impl Slots {
   fn free(&self) -> Counts {
      std::array::from_fn(|kind| self.max[kind].saturating_sub(self.used[kind]))
   }
}

/// A server and what it holds, or the emojis from no known server.
struct Group {
   id:       u64,
   name:     String,
   icon:     Option<String>,
   eligible: bool,
   /// Not known until loaded, as the stickers are for most servers.
   emojis:   Option<Vec<Item>>,
   stickers: Option<Vec<Item>>,
   loading:  Option<Tab>,
   slots:    Option<Slots>,
   /// Discord is being asked for the slots.
   asking:   bool,
   /// It was asked and didn't answer.
   unread:   bool,
}

impl Group {
   fn new(id: u64, name: String) -> Self {
      Self {
         id,
         name,
         icon: None,
         eligible: false,
         emojis: None,
         stickers: None,
         loading: None,
         slots: None,
         asking: false,
         unread: false,
      }
   }

   const fn items(&self, tab: Tab) -> Option<&Vec<Item>> {
      match tab {
         Tab::Emoji => self.emojis.as_ref(),
         Tab::Stickers => self.stickers.as_ref(),
      }
   }
}

/// A server with something to show, and which of its items, `None` while they
/// are not loaded.
struct Section {
   group: usize,
   items: Option<Vec<usize>>,
}

/// A place whose one child is swapped.
struct Slot {
   holder: Node,
   shown:  Option<Node>,
}

impl Slot {
   const fn new(holder: Node) -> Self {
      Self {
         holder,
         shown: None,
      }
   }

   fn show(&mut self, node: Option<Node>) {
      if let Some(old) = self.shown.take() {
         self.holder.remove(&old);
      }
      if let Some(node) = &node {
         self.holder.insert(node, None);
      }
      self.shown = node;
   }
}

struct Tile {
   id:      u64,
   sticker: Option<Sticker>,
   url:     String,
   frame:   Node,
   art:     Slot,
   on:      bool,
}

struct DrawnSection {
   section: usize,
   ticks:   (usize, usize),
   count:   Node,
   action:  Node,
}

struct RailItem {
   group: usize,
   frame: Node,
   icon:  Slot,
   state: (bool, usize),
}

struct Picker {
   tab:        Tab,
   query:      String,
   filter:     Filter,
   collapsed:  HashSet<u64>,
   /// Servers unfolded by hand, which are drawn whatever else is.
   expanded:   HashSet<u64>,
   /// The server the list starts at.
   active:     Option<u64>,
   inspected:  Option<Item>,
   /// Where a Shift click's range starts.
   anchor:     Option<u64>,
   sections:   Vec<Section>,
   tabs:       Slot,
   controls:   Slot,
   search:     Node,
   mark:       Slot,
   rail:       Slot,
   rail_items: Vec<RailItem>,
   list:       Slot,
   scroll:     Option<Slot>,
   tiles:      Vec<Tile>,
   drawn:      Vec<DrawnSection>,
   inspector:  Slot,
}

#[derive(Clone, PartialEq, Eq)]
enum Destination {
   New(String),
   Server(u64),
}

struct DestinationUi {
   filter: String,
   list:   Slot,
   scroll: Option<Slot>,
   side:   Slot,
   /// Each drawn server's words, which its slots go under.
   pills:  HashMap<u64, Slot>,
   name:   Option<Node>,
   extra:  Option<Node>,
}

struct ProgressUi {
   title:   Node,
   bar:     Option<Node>,
   stats:   [Node; 4],
   current: Slot,
   /// The item `current` shows, whether it waits, and the words that say so.
   about:   Option<(u64, bool, Node)>,
   chips:   Slot,
   filled:  usize,
   log:     Node,
   rows:    VecDeque<Node>,
   logged:  usize,
   running: bool,
}

enum Body {
   Picker(Picker),
   Destination(DestinationUi),
   Progress(ProgressUi),
}

/// The choices of the destination step, saved once a clone starts.
struct Choices {
   skip:         bool,
   overflow:     bool,
   base_name:    String,
   max_overflow: u32,
   delay_ms:     u32,
}

impl Choices {
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "both are clamped to small positive numbers"
   )]
   fn load() -> Self {
      let options = Options::load();
      Self {
         skip:         options.skip_duplicates,
         overflow:     options.create_overflow_servers,
         base_name:    match options.new_server_name.trim() {
            "" => DEFAULT_SERVER_NAME.to_owned(),
            name => name.to_owned(),
         },
         max_overflow: options.max_overflow_servers.max(0.0).floor().min(100.0) as u32,
         delay_ms:     options.upload_delay.max(0.0).floor().min(600_000.0) as u32,
      }
   }

   fn save(&self) {
      settings::set("skipDuplicates", &Setting::Switch(self.skip));
      settings::set("createOverflowServers", &Setting::Switch(self.overflow));
      settings::set("newServerName", &Setting::Text(self.base_name.clone()));
   }
}

/// What the user ticked, in the order it was ticked.
#[derive(Default)]
struct Selection {
   items: Vec<Item>,
   ids:   HashSet<u64>,
}

impl Selection {
   fn has(&self, id: u64) -> bool {
      self.ids.contains(&id)
   }

   fn set_many(&mut self, items: &[Item], on: bool) {
      if on {
         for item in items.iter().filter(|item| selectable(item)) {
            if self.ids.insert(item.id) {
               self.items.push(item.clone());
            }
         }
      } else {
         let gone = items.iter().map(|item| item.id).collect::<HashSet<_>>();
         self.ids.retain(|id| !gone.contains(id));
         self.items.retain(|item| !gone.contains(&item.id));
      }
   }

   fn counts(&self) -> Counts {
      let mut counts = [0; 3];
      for item in &self.items {
         counts[item.slot()] += 1;
      }
      counts
   }
}

struct View {
   tag:         u32,
   _mounted:    Mounted,
   _root:       Node,
   subtitle:    Node,
   footer:      Slot,
   body:        Slot,
   step:        Step,
   parts:       Option<Body>,
   groups:      Vec<Group>,
   focus:       Option<u64>,
   /// The tab the first step opens on.
   first:       Tab,
   selection:   Selection,
   destination: Option<Destination>,
   choices:     Choices,
   colors:      &'static Colors,
   light:       bool,
   /// The slots of the servers without any are being asked for.
   learning:    bool,
   /// Clone More was pressed and waits for the servers.
   restarting:  bool,
   presses:     HashMap<u32, (Region, Press)>,
}

thread_local! {
   /// The name of the server each known emoji is from.
   static SOURCES: RefCell<HashMap<u64, Rc<str>>> = RefCell::new(HashMap::new());
   static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
   static NEXT_TAG: Cell<u32> = const { Cell::new(FIRST_TAG) };
}

fn next_tag() -> u32 {
   let tag = NEXT_TAG.get();
   NEXT_TAG.set(tag.checked_add(1).unwrap_or(FIRST_TAG));
   tag
}

/// Discord takes no Lottie stickers from its users.
const fn selectable(item: &Item) -> bool {
   !matches!(item.sticker, Some(Sticker::Lottie))
}

// ---------------------------------------------------------------------------
// Words
// ---------------------------------------------------------------------------

const fn plural(count: usize) -> &'static str {
   if count == 1 { "" } else { "s" }
}

fn describe(counts: Counts) -> String {
   let [still, animated, stickers] = counts;
   let parts = [
      (still > 0).then(|| format!("{still} static")),
      (animated > 0).then(|| format!("{animated} animated")),
      (stickers > 0).then(|| format!("{stickers} sticker{}", plural(stickers as usize))),
   ]
   .into_iter()
   .flatten()
   .collect::<Vec<_>>();
   if parts.is_empty() {
      "nothing".to_owned()
   } else {
      parts.join(", ")
   }
}

fn utf16_len(chars: &[char]) -> usize {
   chars.iter().map(|ch| ch.len_utf16()).sum()
}

/// What a text box of at most `max` UTF-16 units holds once `old` was edited
/// to `new`: it takes no more of what was put in than there is room for.
fn fit(old: &str, new: &str, max: usize) -> String {
   if new.encode_utf16().count() <= max {
      return new.to_owned();
   }
   let old = old.chars().collect::<Vec<_>>();
   let new = new.chars().collect::<Vec<_>>();
   let before = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
   let after = old[before..]
      .iter()
      .rev()
      .zip(new[before..].iter().rev())
      .take_while(|(a, b)| a == b)
      .count();
   let (kept, end) = (&new[..before], &new[new.len() - after..]);
   let mut room = max.saturating_sub(utf16_len(kept) + utf16_len(end));
   let added = new[before..new.len() - after].iter().take_while(|ch| {
      let fits = ch.len_utf16() <= room;
      room = room.saturating_sub(ch.len_utf16());
      fits
   });
   kept.iter().chain(added).chain(end).collect()
}

fn duration(ms: u64) -> String {
   let total = ms.div_ceil(1000);
   let (hours, minutes, seconds) = (total / 3600, total % 3600 / 60, total % 60);
   if hours > 0 {
      format!("{hours}h {minutes}m {seconds}s")
   } else if minutes > 0 {
      format!("{minutes}m {seconds}s")
   } else {
      format!("{seconds}s")
   }
}

fn shown_name(item: &Item) -> String {
   if item.sticker.is_some() {
      item.name.clone()
   } else {
      format!(":{}:", item.name)
   }
}

/// Discord's letters for a server without an icon: the first of each word.
fn acronym(name: &str) -> String {
   let mut out = String::new();
   let mut in_word = false;
   for ch in name.replace("'s ", " ").chars() {
      let word = ch.is_ascii_alphanumeric() || ch == '_';
      if !ch.is_whitespace() && !(word && in_word) {
         out.push(ch);
      }
      in_word = word;
   }
   out
}

fn headline(job: &Job) -> String {
   match &job.status {
      Status::Running => {
         job.waiting_until.map_or_else(
            || format!("Cloning\u{2026} {} / {}", job.processed, job.total),
            |until| {
               format!(
                  "Rate limited by Discord. Resuming in {}",
                  duration(until.saturating_sub(now()))
               )
            },
         )
      },
      Status::Done => {
         let until = job.finished_at.unwrap_or_else(now);
         format!(
            "Finished in {}",
            duration(until.saturating_sub(job.started_at))
         )
      },
      Status::Cancelled => "Cancelled".to_owned(),
      Status::Failed(reason) => format!("Stopped: {reason}"),
   }
}

struct Plan {
   extra:       u32,
   uncapped:    u32,
   unplaceable: u32,
}

fn plan(needed: Counts, free: Counts, choices: &Choices) -> Plan {
   let short: Counts = std::array::from_fn(|kind| needed[kind].saturating_sub(free[kind]));
   let uncapped = (0..3)
      .map(|kind| short[kind].div_ceil(NEW_GUILD_SLOTS[kind]))
      .max()
      .unwrap_or(0);
   let extra = if choices.overflow {
      uncapped.min(choices.max_overflow)
   } else {
      0
   };
   Plan {
      extra,
      uncapped,
      unplaceable: (0..3)
         .map(|kind| short[kind].saturating_sub(extra * NEW_GUILD_SLOTS[kind]))
         .sum(),
   }
}

// ---------------------------------------------------------------------------
// Drawing blocks
// ---------------------------------------------------------------------------

fn column(gap: u32) -> BoxStyle {
   BoxStyle {
      row: false,
      gap,
      align: Align::Stretch,
      justify: Justify::Start,
      wrap: false,
      fill: true,
      width: None,
      min_width: None,
      max_width: None,
      height: None,
      padding: (0, 0),
      margin: (0, 0),
      background: None,
      border: None,
      border_width: 0,
      radius: 0,
      opacity: 1.0,
      hover: None,
      pressable: false,
   }
}

/// A row as wide as what it holds.
fn row(gap: u32) -> BoxStyle {
   BoxStyle {
      row: true,
      align: Align::Center,
      fill: false,
      ..column(gap)
   }
}

fn hover(background: &str) -> BoxHover {
   BoxHover {
      background: Some(background.to_owned()),
      border:     None,
      opacity:    1.0,
   }
}

fn boxed(style: &BoxStyle) -> Drawn {
   Node::create_box(TAG_INERT, style)
}

fn styled(value: &str, size: u32, weight: u32, color: &str) -> Label {
   Label {
      text: value.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   }
}

fn text(value: &str, size: u32, weight: u32, color: &str) -> Drawn {
   Node::create_label(TAG_INERT, &styled(value, size, weight, color))
}

/// Text on one line, cut off where it doesn't fit.
fn line(value: &str, size: u32, weight: u32, color: &str) -> Drawn {
   Node::create_label(TAG_INERT, &Label {
      clip: true,
      ..styled(value, size, weight, color)
   })
}

fn svg(source: &str) -> Drawn {
   Node::create(TAG_INERT, &Component::Icon(Icon::Svg(source.to_owned())))
}

fn image(url: &str, size: u32) -> Drawn {
   Node::create(
      TAG_INERT,
      &Component::Image(Image {
         url:    url.to_owned(),
         width:  size,
         height: size,
      }),
   )
}

fn button(tag: u32, label: &str, style: ButtonStyle, disabled: bool) -> Drawn {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled,
      }),
   )
}

fn input(tag: u32, initial: &str, placeholder: &str, style: InputStyle) -> Drawn {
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

fn scroll(max_height: u32) -> Drawn {
   Node::create(
      TAG_INERT,
      &Component::Scroll(Scroll {
         max_height: Some(max_height),
         columns:    1,
      }),
   )
}

fn divider(colors: &Colors) -> Drawn {
   boxed(&BoxStyle {
      height: Some(1),
      background: Some(colors.border.to_owned()),
      ..column(0)
   })
}

/// Words in the middle of an empty list.
fn empty(words: &str) -> Drawn {
   let holder = boxed(&BoxStyle {
      row: true,
      justify: Justify::Center,
      padding: (16, 32),
      ..column(0)
   })?;
   holder.insert(&text(words, 14, 400, MUTED)?, None);
   Ok(holder)
}

/// A count on the brand color.
fn count_badge(count: &str) -> Drawn {
   let badge = boxed(&BoxStyle {
      justify: Justify::Center,
      min_width: Some(16),
      height: Some(16),
      padding: (4, 0),
      background: Some(BRAND.to_owned()),
      radius: 8,
      ..row(0)
   })?;
   badge.insert(&text(count, 11, 700, "#ffffff")?, None);
   Ok(badge)
}

fn preview_url(item: &Item, size: u32) -> String {
   match item.sticker {
      Some(kind) => {
         let ext = if kind == Sticker::Gif { "gif" } else { "png" };
         format!(
            "https://media.discordapp.net/stickers/{}.{ext}?size={size}",
            item.id
         )
      },
      None => {
         let ext = if item.animated { "gif" } else { "png" };
         format!(
            "https://cdn.discordapp.com/emojis/{}.{ext}?size={size}&quality=lossless",
            item.id
         )
      },
   }
}

/// A server's icon, its letters without one, and a globe for no server.
/// `square` cuts the corners as the picked server's are.
fn guild_icon(group: Option<&Group>, size: u32, square: bool, colors: &Colors) -> Drawn {
   let group = group.filter(|group| group.id != EXTRAS);
   if let Some((group, icon)) = group.and_then(|group| Some((group, group.icon.as_ref()?))) {
      let url = format!(
         "https://cdn.discordapp.com/icons/{}/{icon}.webp?size={}",
         group.id,
         if size <= 32 { 64 } else { 128 }
      );
      // The host rounds a server's picture to three tenths.
      let drawn = if square {
         image(&url, size)
      } else {
         Node::create_avatar(TAG_INERT, &url, size)
      };
      if drawn.is_ok() {
         return drawn;
      }
   }
   let holder = boxed(&BoxStyle {
      justify: Justify::Center,
      width: Some(size),
      min_width: Some(size),
      height: Some(size),
      background: Some(colors.selected.to_owned()),
      radius: if square { size * 3 / 10 } else { size / 2 },
      ..row(0)
   })?;
   let inside = match group {
      Some(group) => line(&acronym(&group.name), (size / 3).max(7), 600, TEXT)?,
      None => svg(GLOBE_ICON)?,
   };
   holder.insert(&inside, None);
   Ok(holder)
}

/// A small word to press.
fn action_words(words: &str) -> Label {
   styled(words, 12, 500, "text-link")
}

fn action_style(disabled: bool, colors: &Colors) -> BoxStyle {
   BoxStyle {
      padding: (6, 2),
      radius: 4,
      opacity: if disabled { 0.5 } else { 1.0 },
      hover: (!disabled).then(|| hover(colors.hover)),
      pressable: !disabled,
      ..row(0)
   }
}

struct Presses<'v>(&'v mut HashMap<u32, (Region, Press)>);

impl Presses<'_> {
   /// Forgets what a region had to press before it is drawn again.
   fn clear(&mut self, region: Region) {
      self.0.retain(|_, (of, _)| *of != region);
   }

   fn add(&mut self, region: Region, press: Press) -> u32 {
      let tag = next_tag();
      self.0.insert(tag, (region, press));
      tag
   }
}

// ---------------------------------------------------------------------------
// The first step
// ---------------------------------------------------------------------------

fn tile_style(on: bool, sticker: Option<Sticker>, colors: &Colors) -> BoxStyle {
   let size = if sticker.is_some() { 104 } else { 48 };
   let lottie = sticker == Some(Sticker::Lottie);
   BoxStyle {
      justify: Justify::Center,
      width: Some(size),
      min_width: Some(size),
      height: Some(size),
      background: on.then(|| PICKED.to_owned()),
      border: on.then(|| BRAND.to_owned()),
      border_width: 2,
      radius: 6,
      opacity: if lottie { 0.4 } else { 1.0 },
      hover: (!on && !lottie).then(|| hover(colors.hover)),
      pressable: true,
      ..row(0)
   }
}

/// An item's picture, with a tick in its corner once it is picked.
fn item_art(url: &str, sticker: bool, on: bool) -> Drawn {
   let size = if sticker { 88 } else { 36 };
   if !on {
      return image(url, size);
   }
   Node::create_picked_image(TAG_INERT, &Image {
      url:    url.to_owned(),
      width:  size,
      height: size,
   })
}

/// A sticker that is no picture shows its name.
fn lottie(words: &str, size: u32, colors: &Colors) -> Drawn {
   let holder = boxed(&BoxStyle {
      justify: Justify::Center,
      width: Some(size),
      min_width: Some(size),
      height: Some(size),
      background: Some(colors.input.to_owned()),
      radius: 4,
      ..row(0)
   })?;
   holder.insert(&line(words, 10, 400, MUTED)?, None);
   Ok(holder)
}

fn draw_tile(item: &Item, on: bool, tag: u32, colors: &Colors) -> Drawn<Tile> {
   let frame = Node::create_box(tag, &tile_style(on, item.sticker, colors))?;
   let mut art = Slot::new(boxed(&row(0))?);
   frame.insert(&art.holder, None);
   let url = preview_url(item, if item.sticker.is_some() { 160 } else { 48 });
   let drawn = match item.sticker {
      Some(Sticker::Lottie) => lottie(&item.name, 88, colors)?,
      // A picture the plugin may not load leaves its name.
      Some(_) => item_art(&url, true, on).or_else(|_| lottie(&item.name, 88, colors))?,
      None => item_art(&url, false, on)?,
   };
   art.show(Some(drawn));
   Ok(Tile {
      id: item.id,
      sticker: item.sticker,
      url,
      frame,
      art,
      on,
   })
}

impl Picker {
   fn new(
      root: &Node,
      focus: Option<u64>,
      (tab, query): (Tab, &str),
      colors: &Colors,
   ) -> Drawn<Self> {
      let head = boxed(&BoxStyle {
         padding: (12, 0),
         ..column(8)
      })?;
      let tabs = boxed(&BoxStyle {
         margin: (12, 0),
         ..column(0)
      })?;
      head.insert(&tabs, None);
      let bar = boxed(&BoxStyle {
         fill: true,
         margin: (0, 8),
         ..row(8)
      })?;
      let search = input(TAG_SEARCH, query, tab.placeholder(), InputStyle::Search)?;
      bar.insert(&search, None);
      let mark = boxed(&row(0))?;
      bar.insert(&mark, None);
      let controls = boxed(&row(0))?;
      bar.insert(&controls, None);
      head.insert(&bar, None);
      root.insert(&head, None);
      root.insert(&divider(colors)?, None);

      let middle = boxed(&BoxStyle {
         align: Align::Stretch,
         fill: true,
         ..row(0)
      })?;
      let rail = boxed(&BoxStyle {
         fill: false,
         width: Some(48),
         min_width: Some(48),
         background: Some(colors.rail.to_owned()),
         ..column(0)
      })?;
      middle.insert(&rail, None);
      // Keeps the lists from closing up over a few items.
      middle.insert(
         &boxed(&BoxStyle {
            fill: false,
            width: Some(0),
            height: Some(LIST_LEAST),
            ..column(0)
         })?,
         None,
      );
      let list = boxed(&BoxStyle {
         padding: (8, 0),
         ..column(0)
      })?;
      middle.insert(&list, None);
      root.insert(&middle, None);
      root.insert(&divider(colors)?, None);

      let inspector = boxed(&BoxStyle {
         justify: Justify::Center,
         height: Some(48),
         padding: (12, 0),
         background: Some(colors.rail.to_owned()),
         ..column(0)
      })?;
      root.insert(&inspector, None);
      Ok(Self {
         tab,
         query: query.to_owned(),
         filter: Filter::All,
         collapsed: HashSet::new(),
         expanded: HashSet::new(),
         active: focus,
         inspected: None,
         anchor: None,
         sections: Vec::new(),
         tabs: Slot::new(tabs),
         controls: Slot::new(controls),
         search,
         mark: Slot::new(mark),
         rail: Slot::new(rail),
         rail_items: Vec::new(),
         list: Slot::new(list),
         scroll: None,
         tiles: Vec::new(),
         drawn: Vec::new(),
         inspector: Slot::new(inspector),
      })
   }

   /// The servers that have something for the tab, search and filter.
   fn find(&mut self, groups: &[Group]) {
      let query = self.query.trim().to_lowercase();
      self.sections.clear();
      for (at, group) in groups.iter().enumerate() {
         let Some(items) = group.items(self.tab) else {
            if query.is_empty() {
               self.sections.push(Section {
                  group: at,
                  items: None,
               });
            }
            continue;
         };
         let found = items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
               let kind = self.tab != Tab::Emoji
                  || match self.filter {
                     Filter::All => true,
                     Filter::Static => !item.animated,
                     Filter::Animated => item.animated,
                  };
               kind && (query.is_empty() || item.name.to_lowercase().contains(&query))
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
         if !found.is_empty() {
            self.sections.push(Section {
               group: at,
               items: Some(found),
            });
         }
      }
   }

   fn section_items<'g>(
      &self,
      section: &'g Section,
      groups: &'g [Group],
   ) -> impl Iterator<Item = &'g Item> + use<'g> {
      let all = groups[section.group].items(self.tab);
      section
         .items
         .iter()
         .flatten()
         .filter_map(move |&index| all?.get(index))
   }

   /// Everything in the servers that are not folded, drawn or not, in order.
   fn shown<'g>(&'g self, groups: &'g [Group]) -> impl Iterator<Item = &'g Item> {
      self
         .sections
         .iter()
         .filter(|section| !self.collapsed.contains(&groups[section.group].id))
         .flat_map(|section| self.section_items(section, groups))
         .filter(|item| selectable(item))
   }

   /// How many of a server's shown items are ticked, and how many could be.
   fn ticked(&self, section: usize, groups: &[Group], selection: &Selection) -> (usize, usize) {
      let (mut ticked, mut all) = (0, 0);
      for item in self.section_items(&self.sections[section], groups) {
         if selectable(item) {
            all += 1;
            ticked += usize::from(selection.has(item.id));
         }
      }
      (ticked, all)
   }

   fn draw_head(
      &mut self,
      groups: &[Group],
      selection: &Selection,
      presses: &mut Presses<'_>,
      colors: &Colors,
   ) -> Drawn<()> {
      presses.clear(Region::Head);
      let tabs = boxed(&row(8))?;
      for (tab, words) in [(Tab::Emoji, "Emoji"), (Tab::Stickers, "Stickers")] {
         let picked = self.tab == tab;
         let holder = Node::create_box(presses.add(Region::Head, Press::Tab(tab)), &BoxStyle {
            padding: (8, 2),
            radius: 4,
            background: picked.then(|| colors.selected.to_owned()),
            hover: (!picked).then(|| hover(colors.hover)),
            pressable: true,
            ..row(6)
         })?;
         holder.insert(
            &text(
               words,
               15,
               500,
               if picked { "interactive-active" } else { MUTED },
            )?,
            None,
         );
         let picked = selection
            .items
            .iter()
            .filter(|item| item.sticker.is_some() == (tab == Tab::Stickers))
            .count();
         if picked > 0 {
            holder.insert(&count_badge(&picked.to_string())?, None);
         }
         tabs.insert(&holder, None);
      }
      self.tabs.show(Some(tabs));

      let mark = if self.query.is_empty() {
         svg(SEARCH_ICON)?
      } else {
         let clear = Node::create_box(presses.add(Region::Head, Press::ClearSearch), &BoxStyle {
            radius: 4,
            hover: Some(hover(colors.hover)),
            pressable: true,
            ..row(0)
         })?;
         clear.insert(&svg(CLOSE_ICON)?, None);
         clear
      };
      self.mark.show(Some(mark));

      let controls = boxed(&row(8))?;
      if self.tab == Tab::Emoji {
         let segments = boxed(&BoxStyle {
            padding: (2, 2),
            radius: 6,
            background: Some(colors.input.to_owned()),
            ..row(0)
         })?;
         for (filter, words) in [
            (Filter::All, "All"),
            (Filter::Static, "Static"),
            (Filter::Animated, "Animated"),
         ] {
            let picked = self.filter == filter;
            let segment = Node::create_box(
               presses.add(Region::Head, Press::Filter(filter)),
               &BoxStyle {
                  padding: (10, 4),
                  radius: 4,
                  background: picked.then(|| colors.selected.to_owned()),
                  hover: (!picked).then(|| hover(colors.hover)),
                  pressable: true,
                  ..row(0)
               },
            )?;
            segment.insert(
               &text(words, 13, 500, if picked { TEXT } else { MUTED })?,
               None,
            );
            segments.insert(&segment, None);
         }
         controls.insert(&segments, None);
      }
      let (nothing, all) = {
         let mut shown = self.shown(groups).peekable();
         let nothing = shown.peek().is_none();
         (
            nothing,
            !nothing && shown.all(|item| selection.has(item.id)),
         )
      };
      controls.insert(
         &button(
            presses.add(Region::Head, Press::SelectShown),
            if all {
               "Deselect shown"
            } else {
               "Select shown"
            },
            ButtonStyle::Secondary,
            nothing,
         )?,
         None,
      );
      self.controls.show(Some(controls));
      Ok(())
   }

   fn rail_state(
      &self,
      group: usize,
      groups: &[Group],
      counts: &HashMap<u64, usize>,
   ) -> (bool, usize) {
      let id = groups[group].id;
      (
         self.active == Some(id),
         counts.get(&id).copied().unwrap_or(0),
      )
   }

   /// How many ticked items of the open tab each server has.
   fn rail_counts(&self, groups: &[Group], selection: &Selection) -> HashMap<u64, usize> {
      let mut counts = HashMap::new();
      let known = groups.iter().map(|group| group.id).collect::<HashSet<_>>();
      for item in &selection.items {
         if item.sticker.is_some() == (self.tab == Tab::Stickers) {
            let id = item.guild.filter(|id| known.contains(id)).unwrap_or(EXTRAS);
            *counts.entry(id).or_insert(0) += 1;
         }
      }
      counts
   }

   fn rail_style((active, _): (bool, usize)) -> BoxStyle {
      BoxStyle {
         fill: false,
         align: Align::Center,
         opacity: if active { 1.0 } else { 0.6 },
         hover: Some(BoxHover {
            background: None,
            border:     None,
            opacity:    1.0,
         }),
         pressable: true,
         ..column(2)
      }
   }

   fn rail_art(group: &Group, (active, count): (bool, usize), colors: &Colors) -> Drawn {
      let holder = boxed(&BoxStyle {
         fill: false,
         align: Align::Center,
         ..column(2)
      })?;
      holder.insert(&guild_icon(Some(group), 32, active, colors)?, None);
      if count > 0 {
         let count = if count > 99 {
            "99+".to_owned()
         } else {
            count.to_string()
         };
         holder.insert(&count_badge(&count)?, None);
      }
      Ok(holder)
   }

   fn draw_rail(
      &mut self,
      groups: &[Group],
      selection: &Selection,
      presses: &mut Presses<'_>,
      colors: &Colors,
   ) -> Drawn<()> {
      presses.clear(Region::Rail);
      let counts = self.rail_counts(groups, selection);
      let area = scroll(LIST_HEIGHT)?;
      let servers = boxed(&BoxStyle {
         align: Align::Center,
         padding: (0, 8),
         ..column(8)
      })?;
      let mut items = Vec::with_capacity(self.sections.len());
      for section in &self.sections {
         let group = &groups[section.group];
         let state = self.rail_state(section.group, groups, &counts);
         let frame = Node::create_box(
            presses.add(Region::Rail, Press::Jump(group.id)),
            &Self::rail_style(state),
         )?;
         let mut icon = Slot::new(boxed(&BoxStyle {
            fill: false,
            ..column(0)
         })?);
         icon.show(Some(Self::rail_art(group, state, colors)?));
         frame.insert(&icon.holder, None);
         servers.insert(&frame, None);
         items.push(RailItem {
            group: section.group,
            frame,
            icon,
            state,
         });
      }
      area.insert(&servers, None);
      self.rail.show(Some(area));
      self.rail_items = items;
      Ok(())
   }

   /// Changes the servers whose count or mark is no longer right, so the list
   /// stays where it is scrolled to.
   fn update_rail(
      &mut self,
      groups: &[Group],
      selection: &Selection,
      colors: &Colors,
   ) -> Drawn<()> {
      let counts = self.rail_counts(groups, selection);
      let mut items = std::mem::take(&mut self.rail_items);
      for item in &mut items {
         let state = self.rail_state(item.group, groups, &counts);
         if state != item.state {
            item.state = state;
            item.frame.update_box(&Self::rail_style(state))?;
            item
               .icon
               .show(Some(Self::rail_art(&groups[item.group], state, colors)?));
         }
      }
      self.rail_items = items;
      Ok(())
   }

   /// A server's row, and the part of it that folds the server on a press. The
   /// host reports a press to every pressable box under the pointer, so Select
   /// all goes beside the part that folds and not in it.
   fn section_head(group: &Group, open: bool, press: u32, colors: &Colors) -> Drawn<(Node, Node)> {
      let head = boxed(&BoxStyle {
         fill: true,
         height: Some(32),
         padding: (4, 0),
         ..row(6)
      })?;
      let fold = Node::create_box(press, &BoxStyle {
         justify: Justify::Between,
         fill: true,
         height: Some(32),
         pressable: true,
         ..row(6)
      })?;
      let left = boxed(&BoxStyle {
         min_width: Some(0),
         ..row(6)
      })?;
      left.insert(&guild_icon(Some(group), 16, true, colors)?, None);
      left.insert(&line(&group.name.to_uppercase(), 12, 600, HEADER)?, None);
      left.insert(&svg(if open { OPEN_ICON } else { SHUT_ICON })?, None);
      fold.insert(&left, None);
      head.insert(&fold, None);
      Ok((head, fold))
   }

   /// Draws every server, from the active one round to the one before it, as
   /// the host can't scroll a list to a place in it. `fresh` starts it at its
   /// top, and otherwise it stays where it is scrolled to.
   fn draw_list(
      &mut self,
      fresh: bool,
      groups: &[Group],
      selection: &Selection,
      presses: &mut Presses<'_>,
      colors: &Colors,
   ) -> Drawn<()> {
      presses.clear(Region::List);
      self.tiles.clear();
      self.drawn.clear();
      let list = boxed(&BoxStyle {
         padding: (0, 4),
         ..column(0)
      })?;
      if self.sections.is_empty() {
         let noun = self.tab.noun();
         let words = if self.query.is_empty() {
            format!("None of your servers have {noun}")
         } else {
            format!("No {noun} match \"{}\"", self.query)
         };
         list.insert(&empty(&words)?, None);
      }
      let first = self
         .sections
         .iter()
         .position(|section| Some(groups[section.group].id) == self.active)
         .unwrap_or(0);
      let mut tiles = Vec::new();
      let mut drawn = Vec::new();
      let mut left = DRAWN_TILES;
      for at in (first..self.sections.len()).chain(0..first) {
         let section = &self.sections[at];
         let group = &groups[section.group];
         let size = section.items.as_ref().map_or(0, Vec::len);
         let mut folded = self.collapsed.contains(&group.id);
         if !folded && at != first && !self.expanded.contains(&group.id) {
            if size > left {
               // This one and those after it wait for a press.
               folded = true;
               left = 0;
            } else {
               left -= size;
            }
         } else if !folded && at == first {
            left = left.saturating_sub(size);
         }

         let press = presses.add(
            Region::List,
            if folded {
               Press::Expand(group.id)
            } else {
               Press::Collapse(group.id)
            },
         );
         let (head, fold) = Self::section_head(group, !folded, press, colors)?;
         list.insert(&head, None);
         let Some(items) = &section.items else {
            if !folded {
               let note = boxed(&BoxStyle {
                  padding: (4, 8),
                  ..row(8)
               })?;
               let noun = if self.tab == Tab::Emoji {
                  "Emojis"
               } else {
                  "Stickers"
               };
               note.insert(
                  &text(
                     &format!("{noun} for this server haven't been loaded yet."),
                     13,
                     400,
                     MUTED,
                  )?,
                  None,
               );
               let loading = group.loading == Some(self.tab);
               let load = Node::create_box(
                  presses.add(Region::List, Press::Load(group.id)),
                  &action_style(loading, colors),
               )?;
               load.insert(
                  &Node::create_label(
                     TAG_INERT,
                     &action_words(if loading { "Loading\u{2026}" } else { "Load" }),
                  )?,
                  None,
               );
               note.insert(&load, None);
               list.insert(&note, None);
            }
            continue;
         };

         let (ticked, all) = self.ticked(at, groups, selection);
         let count = Node::create_label(TAG_INERT, &Self::count_words(ticked, all))?;
         fold.insert(&count, None);
         let select = Node::create_box(
            presses.add(Region::List, Press::SelectSection(group.id)),
            &action_style(all == 0, colors),
         )?;
         let action = Node::create_label(TAG_INERT, &Self::select_words(ticked, all))?;
         select.insert(&action, None);
         head.insert(&select, None);
         drawn.push(DrawnSection {
            section: at,
            ticks: (ticked, all),
            count,
            action,
         });
         if folded {
            continue;
         }

         let grid = boxed(&BoxStyle {
            align: Align::Start,
            wrap: true,
            fill: true,
            margin: (2, 8),
            ..row(if self.tab == Tab::Emoji { 2 } else { 8 })
         })?;
         for &index in items {
            let Some(item) = group.items(self.tab).and_then(|all| all.get(index)) else {
               continue;
            };
            let tag = presses.add(Region::List, Press::Tile {
               group: section.group,
               index,
            });
            let tile = draw_tile(item, selection.has(item.id), tag, colors)?;
            grid.insert(&tile.frame, None);
            tiles.push(tile);
         }
         list.insert(&grid, None);
      }
      self.tiles = tiles;
      self.drawn = drawn;
      if !fresh && let Some(scroll) = &mut self.scroll {
         scroll.show(Some(list));
         return Ok(());
      }
      let area = scroll(LIST_HEIGHT)?;
      self.list.show(Some(boxed(&column(0))?));
      if let Some(holder) = &self.list.shown {
         holder.insert(&area, None);
      }
      let mut area = Slot::new(area);
      area.show(Some(list));
      self.scroll = Some(area);
      Ok(())
   }

   fn count_words(ticked: usize, all: usize) -> Label {
      let words = if ticked > 0 {
         format!("{ticked}/{all}")
      } else {
         all.to_string()
      };
      styled(&words, 12, 500, HEADER)
   }

   fn select_words(ticked: usize, all: usize) -> Label {
      action_words(if all > 0 && ticked == all {
         "Deselect all"
      } else {
         "Select all"
      })
   }

   fn draw_inspector(
      &mut self,
      groups: &[Group],
      selection: &Selection,
      presses: &mut Presses<'_>,
      colors: &Colors,
   ) -> Drawn<()> {
      presses.clear(Region::Inspector);
      let bar = boxed(&BoxStyle {
         justify: Justify::Between,
         fill: true,
         ..row(10)
      })?;
      let left = boxed(&BoxStyle {
         min_width: Some(0),
         ..row(10)
      })?;
      if let Some(item) = &self.inspected {
         let picture = if item.sticker == Some(Sticker::Lottie) {
            lottie("JSON", 28, colors)
         } else {
            image(&preview_url(item, 64), 28).or_else(|_| lottie("", 28, colors))
         };
         left.insert(&picture?, None);
         let about = boxed(&BoxStyle {
            fill: false,
            min_width: Some(0),
            ..column(0)
         })?;
         about.insert(&line(&shown_name(item), 14, 600, TEXT)?, None);
         let sub = match item.sticker {
            Some(Sticker::Lottie) => "Lottie stickers can't be uploaded by users".to_owned(),
            _ => {
               let from = item
                  .guild
                  .and_then(|id| groups.iter().find(|group| group.id == id))
                  .map_or("a server you're not in", |group| &group.name);
               format!("from {from}")
            },
         };
         about.insert(&line(&sub, 12, 400, MUTED)?, None);
         left.insert(&about, None);
      } else {
         left.insert(
            &line(
               "Click to select \u{b7} Shift-click selects a range",
               12,
               400,
               MUTED,
            )?,
            None,
         );
      }
      bar.insert(&left, None);
      let right = boxed(&row(10))?;
      let words = if selection.items.is_empty() {
         "Nothing selected".to_owned()
      } else {
         format!("{} selected", describe(selection.counts()))
      };
      right.insert(&text(&words, 13, 400, MUTED)?, None);
      right.insert(
         &button(
            presses.add(Region::Inspector, Press::ClearSelection),
            "Clear",
            ButtonStyle::Secondary,
            selection.items.is_empty(),
         )?,
         None,
      );
      bar.insert(&right, None);
      self.inspector.show(Some(bar));
      Ok(())
   }

   /// Shows a changed selection on what is drawn, without drawing the tiles
   /// again.
   fn update_ticks(
      &mut self,
      groups: &[Group],
      selection: &Selection,
      presses: &mut Presses<'_>,
      colors: &Colors,
   ) -> Drawn<()> {
      for tile in &mut self.tiles {
         let on = selection.has(tile.id);
         if on != tile.on {
            tile.on = on;
            tile
               .frame
               .update_box(&tile_style(on, tile.sticker, colors))?;
            tile
               .art
               .show(Some(item_art(&tile.url, tile.sticker.is_some(), on)?));
         }
      }
      let mut drawn = std::mem::take(&mut self.drawn);
      for section in &mut drawn {
         let ticks = self.ticked(section.section, groups, selection);
         if ticks != section.ticks {
            section.ticks = ticks;
            let (ticked, all) = ticks;
            section
               .count
               .update_label(&Self::count_words(ticked, all))?;
            section
               .action
               .update_label(&Self::select_words(ticked, all))?;
         }
      }
      self.drawn = drawn;
      self.update_rail(groups, selection, colors)?;
      self.draw_head(groups, selection, presses, colors)?;
      self.draw_inspector(groups, selection, presses, colors)
   }
}

// ---------------------------------------------------------------------------
// The second step
// ---------------------------------------------------------------------------

fn dest_style(active: bool, colors: &Colors) -> BoxStyle {
   BoxStyle {
      fill: true,
      // The border has its room in the original's padding of 8.
      padding: (6, 6),
      background: active.then(|| PICKED.to_owned()),
      border: active.then(|| BRAND.to_owned()),
      border_width: 2,
      radius: 6,
      hover: (!active).then(|| hover(colors.hover)),
      pressable: true,
      ..row(12)
   }
}

fn pills(slots: &Slots, needed: Counts, colors: &Colors) -> Drawn {
   let holder = boxed(&BoxStyle {
      wrap: true,
      ..row(4)
   })?;
   let free = slots.free();
   for kind in 0..3 {
      let color = if needed[kind] == 0 {
         MUTED
      } else if free[kind] < needed[kind] {
         YELLOW
      } else {
         GREEN
      };
      let pill = boxed(&BoxStyle {
         padding: (6, 1),
         radius: 4,
         background: Some(colors.input.to_owned()),
         ..row(0)
      })?;
      let words = format!(
         "{} {}/{}",
         SLOT_LABELS[kind], slots.used[kind], slots.max[kind]
      );
      pill.insert(&text(&words, 11, 500, color)?, None);
      holder.insert(&pill, None);
   }
   Ok(holder)
}

fn card(colors: &Colors, title: Option<&str>) -> Drawn {
   let card = boxed(&BoxStyle {
      padding: (12, 12),
      radius: 8,
      background: Some(colors.bg.to_owned()),
      border: Some(colors.border.to_owned()),
      border_width: 1,
      ..column(10)
   })?;
   if let Some(title) = title {
      card.insert(&text(&title.to_uppercase(), 12, 600, HEADER)?, None);
   }
   Ok(card)
}

/// Pressing the words flips the switch too. The switch is beside them, as one
/// press on both would flip it twice.
fn option_row(title: &str, note: &str, on: bool, switch: u32, press: u32) -> Drawn {
   let whole = boxed(&BoxStyle {
      fill: true,
      ..row(12)
   })?;
   let words = Node::create_box(press, &BoxStyle {
      pressable: true,
      ..column(0)
   })?;
   words.insert(&text(title, 14, 600, TEXT)?, None);
   words.insert(&text(note, 12, 400, MUTED)?, None);
   whole.insert(&words, None);
   whole.insert(
      &Node::create(
         switch,
         &Component::Toggle(Toggle {
            label: String::new(),
            on,
         }),
      )?,
      None,
   );
   Ok(whole)
}

impl DestinationUi {
   fn new(root: &Node, filter: &str, colors: &Colors) -> Drawn<Self> {
      // 1.3 to 1 of the dialog's 1232 pixels, which shrink together.
      let left = boxed(&BoxStyle {
         fill: false,
         width: Some(687),
         min_width: Some(0),
         ..column(8)
      })?;
      let bar = boxed(&BoxStyle {
         fill: true,
         ..row(8)
      })?;
      bar.insert(
         &input(
            TAG_DEST_SEARCH,
            filter,
            "Search your servers",
            InputStyle::Search,
         )?,
         None,
      );
      bar.insert(&svg(SEARCH_ICON)?, None);
      left.insert(&bar, None);
      let list = boxed(&BoxStyle {
         padding: (4, 4),
         radius: 8,
         background: Some(colors.bg.to_owned()),
         border: Some(colors.border.to_owned()),
         border_width: 1,
         ..column(0)
      })?;
      left.insert(&list, None);
      root.insert(&left, None);
      let side = boxed(&BoxStyle {
         fill: false,
         width: Some(529),
         min_width: Some(240),
         ..column(0)
      })?;
      root.insert(&side, None);
      Ok(Self {
         filter: filter.to_owned(),
         list:   Slot::new(list),
         scroll: None,
         side:   Slot::new(side),
         pills:  HashMap::new(),
         name:   None,
         extra:  None,
      })
   }

   fn draw_list(
      &mut self,
      fresh: bool,
      groups: &[Group],
      destination: Option<&Destination>,
      needed: Counts,
      presses: &mut Presses<'_>,
      colors: &Colors,
   ) -> Drawn<()> {
      presses.clear(Region::List);
      self.pills.clear();
      self.name = None;
      let list = boxed(&column(4))?;
      let making = match destination {
         Some(Destination::New(name)) => Some(name),
         _ => None,
      };
      let create = Node::create_box(
         presses.add(Region::List, Press::PickNew),
         &dest_style(making.is_some(), colors),
      )?;
      let plus = boxed(&BoxStyle {
         justify: Justify::Center,
         width: Some(40),
         min_width: Some(40),
         height: Some(40),
         radius: 20,
         background: Some(colors.selected.to_owned()),
         ..row(0)
      })?;
      plus.insert(&svg(PLUS_ICON)?, None);
      create.insert(&plus, None);
      let words = boxed(&BoxStyle {
         min_width: Some(0),
         ..column(4)
      })?;
      words.insert(&line("Create a new server", 14, 600, TEXT)?, None);
      words.insert(
         &text(
            "Fresh server with 50 static, 50 animated and 5 sticker slots",
            12,
            400,
            MUTED,
         )?,
         None,
      );
      create.insert(&words, None);
      list.insert(&create, None);
      if let Some(name) = making {
         let holder = boxed(&BoxStyle {
            fill: true,
            padding: (8, 0),
            margin: (0, 8),
            ..row(0)
         })?;
         holder.insert(
            &boxed(&BoxStyle {
               width: Some(52),
               min_width: Some(52),
               ..row(0)
            })?,
            None,
         );
         let field = input(TAG_NEW_NAME, name, "Server name", InputStyle::Plain)?;
         // Typing in the search box draws this again and must keep the cursor.
         if !fresh {
            let _ = field.focus_input();
         }
         holder.insert(&field, None);
         self.name = Some(field);
         list.insert(&holder, None);
      }

      let query = self.filter.trim().to_lowercase();
      let mut any = false;
      for group in groups
         .iter()
         .filter(|group| group.eligible && group.name.to_lowercase().contains(&query))
      {
         any = true;
         let active = destination == Some(&Destination::Server(group.id));
         let server = Node::create_box(
            presses.add(Region::List, Press::PickServer(group.id)),
            &dest_style(active, colors),
         )?;
         server.insert(&guild_icon(Some(group), 40, false, colors)?, None);
         let words = boxed(&BoxStyle {
            min_width: Some(0),
            ..column(4)
         })?;
         words.insert(&line(&group.name, 14, 600, TEXT)?, None);
         server.insert(&words, None);
         list.insert(&server, None);
         let mut words = Slot::new(words);
         if let Some(slots) = &group.slots {
            words.show(Some(pills(slots, needed, colors)?));
         }
         self.pills.insert(group.id, words);
      }
      if !any {
         list.insert(
            &empty(if self.filter.is_empty() {
               "You can't add expressions to any of your servers. Create a new one instead"
            } else {
               "No matching servers you can add expressions to"
            })?,
            None,
         );
      }
      if !fresh && let Some(scroll) = &mut self.scroll {
         scroll.show(Some(list));
         return Ok(());
      }
      let area = scroll(DEST_LIST_HEIGHT)?;
      let mut inner = Slot::new(area);
      inner.show(Some(list));
      let holder = boxed(&column(0))?;
      holder.insert(&inner.holder, None);
      self.list.show(Some(holder));
      self.scroll = Some(inner);
      Ok(())
   }

   fn draw_side(
      &mut self,
      groups: &[Group],
      destination: Option<&Destination>,
      needed: Counts,
      choices: &Choices,
      presses: &mut Presses<'_>,
      colors: &Colors,
   ) -> Drawn<()> {
      presses.clear(Region::Side);
      let side = boxed(&column(12))?;
      let total = needed.iter().sum::<u32>();

      let picked = card(colors, Some("Selected"))?;
      picked.insert(
         &text(
            &format!(
               "{total} item{}: {}",
               plural(total as usize),
               describe(needed)
            ),
            14,
            400,
            TEXT,
         )?,
         None,
      );
      side.insert(&picked, None);

      let options = card(colors, None)?;
      options.insert(
         &option_row(
            "Skip duplicates",
            "Don't upload anything whose name already exists in the destination.",
            choices.skip,
            TAG_SKIP,
            presses.add(Region::Side, Press::Skip),
         )?,
         None,
      );
      options.insert(
         &option_row(
            "Create servers when full",
            &format!(
               "Make extra servers (up to {}) once the destination runs out of slots.",
               choices.max_overflow
            ),
            choices.overflow,
            TAG_OVERFLOW,
            presses.add(Region::Side, Press::Overflow),
         )?,
         None,
      );
      self.extra = None;
      if choices.overflow {
         let field = boxed(&column(4))?;
         field.insert(&text("Name for extra servers", 12, 400, MUTED)?, None);
         let name = input(TAG_EXTRA_NAME, &choices.base_name, "", InputStyle::Plain)?;
         field.insert(&name, None);
         self.extra = Some(name);
         options.insert(&field, None);
      }
      side.insert(&options, None);
      side.insert(
         &plan_card(groups, destination, needed, choices, colors)?,
         None,
      );
      side.insert(
         &text(
            "Discord rate-limits expression uploads hard, so big clones can take a while. Cloning \
             keeps going in the background if you close this window.",
            12,
            400,
            MUTED,
         )?,
         None,
      );
      if job_running() {
         side.insert(
            &text(
               "Another clone is still running. Wait for it to finish or cancel it first.",
               14,
               400,
               YELLOW,
            )?,
            None,
         );
      }
      let area = scroll(SIDE_HEIGHT)?;
      area.insert(&side, None);
      self.side.show(Some(area));
      Ok(())
   }
}

fn plan_card(
   groups: &[Group],
   destination: Option<&Destination>,
   needed: Counts,
   choices: &Choices,
   colors: &Colors,
) -> Drawn {
   let card = card(colors, Some("Plan"))?;
   let body = boxed(&column(6))?;
   card.insert(&body, None);
   let (name, free) = match destination {
      None => {
         body.insert(&text("Pick a destination.", 14, 400, TEXT)?, None);
         return Ok(card);
      },
      Some(Destination::New(_)) => ("New server", NEW_GUILD_SLOTS),
      Some(Destination::Server(id)) => {
         let group = groups.iter().find(|group| group.id == *id);
         let Some((group, slots)) = group.and_then(|group| Some((group, group.slots?))) else {
            let words = if group.is_some_and(|group| group.unread) {
               text("Couldn't load that server's slots", 14, 400, YELLOW)?
            } else {
               text("Loading\u{2026}", 14, 400, TEXT)?
            };
            body.insert(&words, None);
            return Ok(card);
         };
         (group.name.as_str(), slots.free())
      },
   };
   body.insert(
      &text(
         &format!("{name} has room for {}.", describe(free)),
         14,
         400,
         TEXT,
      )?,
      None,
   );
   let plan = plan(needed, free, choices);
   if plan.extra > 0 {
      body.insert(
         &text(
            &format!(
               "Will create {} extra server{} for the overflow.",
               plan.extra,
               plural(plan.extra as usize)
            ),
            14,
            400,
            TEXT,
         )?,
         None,
      );
   }
   if plan.unplaceable > 0 {
      let why = if !choices.overflow {
         ". Turn on \"Create servers when full\" to fit everything".to_owned()
      } else if plan.uncapped > choices.max_overflow {
         format!(
            " (needs {} extra servers; the limit is {})",
            plan.uncapped, choices.max_overflow
         )
      } else {
         String::new()
      };
      body.insert(
         &text(
            &format!(
               "{} item{} won't fit and will be skipped{why}.",
               plan.unplaceable,
               plural(plan.unplaceable as usize)
            ),
            14,
            400,
            YELLOW,
         )?,
         None,
      );
   }
   if choices.skip {
      body.insert(
         &text(
            "Duplicates are skipped, so the real numbers may come in lower.",
            12,
            400,
            MUTED,
         )?,
         None,
      );
   }
   Ok(card)
}

// ---------------------------------------------------------------------------
// The last step
// ---------------------------------------------------------------------------

fn title_label(job: &Job) -> Label {
   let color = if matches!(job.status, Status::Failed(_)) {
      YELLOW
   } else {
      TEXT
   };
   styled(&headline(job), 16, 600, color)
}

fn stat_labels(job: &Job) -> [Label; 4] {
   [
      (format!("{} cloned", job.succeeded), GREEN),
      (format!("{} skipped", job.skipped), YELLOW),
      (format!("{} failed", job.failed), RED),
      (
         format!("{} remaining", job.total.saturating_sub(job.processed)),
         MUTED,
      ),
   ]
   .map(|(words, color)| styled(&words, 12, 600, color))
}

fn done_part(job: &Job) -> Progress {
   #[expect(clippy::cast_precision_loss, reason = "counts stay far below 2^24")]
   let value = if job.total == 0 {
      1.0
   } else {
      job.processed as f32 / job.total as f32
   };
   Progress {
      value,
      label: "Clone progress".to_owned(),
   }
}

fn log_row(entry: &LogEntry, colors: &Colors) -> Drawn {
   let (words, color) = match entry.outcome {
      Outcome::Success => ("CLONED", GREEN),
      Outcome::Skipped => ("SKIPPED", YELLOW),
      Outcome::Failed => ("FAILED", RED),
      Outcome::Info => ("INFO", MUTED),
   };
   let line_box = boxed(&BoxStyle {
      fill: true,
      height: Some(28),
      padding: (6, 0),
      radius: 4,
      hover: Some(hover(colors.hover)),
      ..row(8)
   })?;
   let cell = |width: u32| {
      boxed(&BoxStyle {
         width: Some(width),
         min_width: Some(width),
         ..row(0)
      })
   };
   let status = cell(64)?;
   status.insert(&text(words, 11, 700, color)?, None);
   line_box.insert(&status, None);
   let picture = cell(24)?;
   let name = cell(180)?;
   if let Some(item) = &entry.item {
      if let Ok(art) = image(&preview_url(item, 32), 22) {
         picture.insert(&art, None);
      }
      name.insert(&line(&item.name, 13, 600, TEXT)?, None);
   }
   line_box.insert(&picture, None);
   line_box.insert(&name, None);
   let message = boxed(&BoxStyle {
      fill: true,
      ..row(0)
   })?;
   message.insert(&line(&entry.message, 13, 400, MUTED)?, None);
   line_box.insert(&message, None);
   Ok(line_box)
}

impl ProgressUi {
   fn new(root: &Node, job: &Job, colors: &Colors) -> Drawn<Self> {
      let head = boxed(&column(8))?;
      let title = Node::create_label(TAG_INERT, &title_label(job))?;
      head.insert(&title, None);
      let bar = Node::create_progress(TAG_INERT, &done_part(job)).ok();
      if let Some(bar) = &bar {
         head.insert(bar, None);
      }
      let chips = boxed(&BoxStyle {
         wrap: true,
         ..row(6)
      })?;
      let mut stats = Vec::with_capacity(4);
      for label in stat_labels(job) {
         let chip = boxed(&BoxStyle {
            padding: (8, 2),
            radius: 4,
            background: Some(colors.input.to_owned()),
            ..row(0)
         })?;
         let words = Node::create_label(TAG_INERT, &label)?;
         chip.insert(&words, None);
         chips.insert(&chip, None);
         stats.push(words);
      }
      head.insert(&chips, None);
      root.insert(&head, None);
      let current = boxed(&column(0))?;
      root.insert(&current, None);
      let destinations = boxed(&column(0))?;
      root.insert(&destinations, None);
      let frame = boxed(&BoxStyle {
         padding: (4, 4),
         radius: 8,
         background: Some(colors.bg.to_owned()),
         border: Some(colors.border.to_owned()),
         border_width: 1,
         ..column(0)
      })?;
      let area = scroll(LOG_HEIGHT)?;
      let log = boxed(&column(0))?;
      area.insert(&log, None);
      frame.insert(&area, None);
      root.insert(&frame, None);
      Ok(Self {
         title,
         bar,
         stats: stats.try_into().map_err(|_| UiError::Failed)?,
         current: Slot::new(current),
         about: None,
         chips: Slot::new(destinations),
         filled: 0,
         log,
         rows: VecDeque::new(),
         logged: 0,
         running: job.running(),
      })
   }

   fn update(&mut self, job: &Job, presses: &mut Presses<'_>, colors: &Colors) -> Drawn<()> {
      self.title.update_label(&title_label(job))?;
      if let Some(bar) = &self.bar {
         let _ = bar.update_progress(&done_part(job));
      }
      for (node, label) in self.stats.iter().zip(stat_labels(job)) {
         node.update_label(&label)?;
      }
      let waiting = job.waiting_until.is_some();
      match (&job.current, &mut self.about) {
         (Some(item), Some((id, waited, words))) if *id == item.id => {
            if *waited != waiting {
               words.update_label(&doing(waiting))?;
               *waited = waiting;
            }
         },
         (Some(item), about) => {
            let (row, words) = current_row(item, waiting, colors)?;
            self.current.show(Some(row));
            *about = Some((item.id, waiting, words));
         },
         (None, about) => {
            if about.take().is_some() {
               self.current.show(None);
            }
         },
      }
      if self.filled != job.filled.len() {
         presses.clear(Region::Chips);
         let chips = boxed(&BoxStyle {
            wrap: true,
            fill: true,
            ..row(6)
         })?;
         for server in &job.filled {
            let chip = Node::create_box(
               presses.add(Region::Chips, Press::GoTo(server.id)),
               &BoxStyle {
                  padding: (8, 4),
                  radius: 16,
                  background: Some(colors.bg.to_owned()),
                  border: Some(colors.border.to_owned()),
                  border_width: 1,
                  hover: Some(hover(colors.hover)),
                  pressable: true,
                  ..row(6)
               },
            )?;
            let group = Group {
               icon: server.icon.clone(),
               ..Group::new(server.id, server.name.clone())
            };
            chip.insert(&guild_icon(Some(&group), 20, false, colors)?, None);
            chip.insert(&text(&server.name, 13, 400, TEXT)?, None);
            if server.created {
               let new = boxed(&BoxStyle {
                  padding: (4, 0),
                  radius: 3,
                  background: Some(BRAND.to_owned()),
                  ..row(0)
               })?;
               new.insert(&text("NEW", 10, 700, "#ffffff")?, None);
               chip.insert(&new, None);
            }
            chips.insert(&chip, None);
         }
         self.chips.show(Some(chips));
         self.filled = job.filled.len();
      }
      // The latest line is on top, so each new one goes before the others.
      let fresh = job
         .logged
         .saturating_sub(self.logged)
         .min(job.log.len())
         .min(MAX_RENDERED_LOG);
      for entry in job.log.iter().skip(job.log.len() - fresh) {
         let line = log_row(entry, colors)?;
         self.log.insert(&line, self.rows.front());
         self.rows.push_front(line);
      }
      self.logged = job.logged;
      while self.rows.len() > MAX_RENDERED_LOG {
         if let Some(old) = self.rows.pop_back() {
            self.log.remove(&old);
         }
      }
      Ok(())
   }
}

/// What happens to the current item.
fn doing(waiting: bool) -> Label {
   Label {
      clip: true,
      ..styled(
         if waiting {
            "Waiting for the rate limit\u{2026}"
         } else {
            "Uploading\u{2026}"
         },
         12,
         400,
         MUTED,
      )
   }
}

/// The current item's row and the words in it that change.
fn current_row(item: &Item, waiting: bool, colors: &Colors) -> Drawn<(Node, Node)> {
   let holder = boxed(&BoxStyle {
      fill: true,
      height: Some(48),
      padding: (12, 0),
      background: Some(colors.rail.to_owned()),
      border: Some(colors.border.to_owned()),
      border_width: 1,
      radius: 8,
      ..row(10)
   })?;
   if let Ok(picture) = image(&preview_url(item, 64), 28) {
      holder.insert(&picture, None);
   }
   let words = boxed(&BoxStyle {
      min_width: Some(0),
      ..column(0)
   })?;
   words.insert(&line(&shown_name(item), 14, 600, TEXT)?, None);
   let about = Node::create_label(TAG_INERT, &doing(waiting))?;
   words.insert(&about, None);
   holder.insert(&words, None);
   Ok((holder, about))
}

// ---------------------------------------------------------------------------
// The window
// ---------------------------------------------------------------------------

impl View {
   /// Draws the step anew, with `keep` as it was searched and folded.
   fn draw_step(&mut self, keep: bool) -> Drawn<()> {
      self.presses.clear();
      let old = self.parts.take().filter(|_| keep);
      let mut presses = Presses(&mut self.presses);
      let colors = self.colors;
      let (body, parts) = match self.step {
         Step::Pick => {
            let root = boxed(&BoxStyle {
               radius: 8,
               background: Some(colors.bg.to_owned()),
               border: Some(colors.border.to_owned()),
               border_width: 1,
               ..column(0)
            })?;
            let mut picker = if let Some(Body::Picker(old)) = old {
               Picker {
                  filter: old.filter,
                  collapsed: old.collapsed,
                  expanded: old.expanded,
                  inspected: old.inspected,
                  anchor: old.anchor,
                  ..Picker::new(&root, old.active, (old.tab, &old.query), colors)?
               }
            } else {
               let picker = Picker::new(&root, self.focus, (self.first, ""), colors)?;
               let _ = picker.search.focus_input();
               picker
            };
            picker.find(&self.groups);
            picker.draw_head(&self.groups, &self.selection, &mut presses, colors)?;
            picker.draw_rail(&self.groups, &self.selection, &mut presses, colors)?;
            picker.draw_list(true, &self.groups, &self.selection, &mut presses, colors)?;
            picker.draw_inspector(&self.groups, &self.selection, &mut presses, colors)?;
            (root, Body::Picker(picker))
         },
         Step::Destination => {
            let root = boxed(&BoxStyle {
               align: Align::Start,
               fill: true,
               ..row(16)
            })?;
            let needed = self.selection.counts();
            let picked = self.destination.as_ref();
            let filter = match old {
               Some(Body::Destination(old)) => old.filter,
               _ => String::new(),
            };
            let mut ui = DestinationUi::new(&root, &filter, colors)?;
            ui.draw_list(true, &self.groups, picked, needed, &mut presses, colors)?;
            ui.draw_side(
               &self.groups,
               picked,
               needed,
               &self.choices,
               &mut presses,
               colors,
            )?;
            (root, Body::Destination(ui))
         },
         Step::Progress => {
            let root = boxed(&column(12))?;
            let ui = JOB.with_borrow(|job| {
               let job = job.as_ref().ok_or(UiError::Failed)?;
               let mut ui = ProgressUi::new(&root, job, colors)?;
               ui.update(job, &mut presses, colors)?;
               Ok::<_, UiError>(ui)
            })?;
            (root, Body::Progress(ui))
         },
      };
      self.body.show(Some(body));
      self.parts = Some(parts);
      self.draw_frame()
   }

   /// The subtitle and the buttons under the step.
   fn draw_frame(&mut self) -> Drawn<()> {
      let running = matches!(&self.parts, Some(Body::Progress(ui)) if ui.running);
      let mut presses = Presses(&mut self.presses);
      presses.clear(Region::Footer);
      let next = format!("Next ({})", self.selection.items.len());
      let nothing = self.selection.items.is_empty();
      let (subtitle, actions) = match self.step {
         Step::Pick => {
            ("Pick the emojis and stickers you want to copy.", [
               ("Cancel", ButtonStyle::Secondary, false, Press::Close),
               (next.as_str(), ButtonStyle::Primary, nothing, Press::Next),
            ])
         },
         Step::Destination => {
            let ready = match &self.destination {
               Some(Destination::New(name)) => sanitize_server_name(name).chars().count() >= 2,
               Some(Destination::Server(id)) => self.groups.iter().any(|group| group.id == *id),
               None => false,
            };
            ("Choose where they should go.", [
               ("Back", ButtonStyle::Secondary, false, Press::Back),
               (
                  "Start Cloning",
                  ButtonStyle::Primary,
                  !ready || nothing || job_running(),
                  Press::Start,
               ),
            ])
         },
         Step::Progress if running => {
            (
               "You can close this window. Cloning continues in the background.",
               [
                  ("Hide", ButtonStyle::Secondary, false, Press::Close),
                  (
                     "Cancel Clone",
                     ButtonStyle::Danger,
                     false,
                     Press::CancelClone,
                  ),
               ],
            )
         },
         Step::Progress => {
            ("Done.", [
               (
                  "Clone More",
                  ButtonStyle::Secondary,
                  self.restarting,
                  Press::Restart,
               ),
               ("Close", ButtonStyle::Primary, false, Press::Close),
            ])
         },
      };
      self
         .subtitle
         .update_label(&styled(subtitle, 14, 400, "text-subtle"))?;
      let buttons = boxed(&row(8))?;
      for (label, style, disabled, press) in actions {
         let tag = presses.add(Region::Footer, press);
         buttons.insert(&button(tag, label, style, disabled)?, None);
      }
      self.footer.show(Some(buttons));
      Ok(())
   }

   fn go(&mut self, step: Step) -> Drawn<()> {
      self.step = step;
      self.draw_step(false)
   }

   fn ticks_changed(&mut self) -> Drawn<()> {
      if let Some(Body::Picker(picker)) = &mut self.parts {
         picker.update_ticks(
            &self.groups,
            &self.selection,
            &mut Presses(&mut self.presses),
            self.colors,
         )?;
      }
      self.draw_frame()
   }

   /// Draws the picker again for another tab, search or filter. `focus` is
   /// the server it then starts at.
   fn results_changed(&mut self, focus: Option<u64>) -> Drawn<()> {
      let Some(Body::Picker(picker)) = &mut self.parts else {
         return Ok(());
      };
      let mut presses = Presses(&mut self.presses);
      picker.find(&self.groups);
      let there = |id: &u64| {
         picker
            .sections
            .iter()
            .any(|section| self.groups[section.group].id == *id)
      };
      picker.active = focus.filter(there).or_else(|| {
         picker
            .sections
            .first()
            .map(|section| self.groups[section.group].id)
      });
      picker.draw_head(&self.groups, &self.selection, &mut presses, self.colors)?;
      picker.draw_rail(&self.groups, &self.selection, &mut presses, self.colors)?;
      picker.draw_list(
         true,
         &self.groups,
         &self.selection,
         &mut presses,
         self.colors,
      )
   }

   /// Draws the list again in place, for a server folded or loaded.
   fn list_changed(&mut self) -> Drawn<()> {
      let Some(Body::Picker(picker)) = &mut self.parts else {
         return Ok(());
      };
      let mut presses = Presses(&mut self.presses);
      let before = picker.sections.len();
      picker.find(&self.groups);
      // A server that turned out to hold nothing gives its place to the next.
      if let Some(at) = self
         .groups
         .iter()
         .position(|group| Some(group.id) == picker.active)
         && picker.sections.iter().all(|section| section.group != at)
      {
         picker.active = picker
            .sections
            .iter()
            .find(|section| section.group > at)
            .or_else(|| picker.sections.first())
            .map(|section| self.groups[section.group].id);
      }
      if before != picker.sections.len() {
         picker.draw_rail(&self.groups, &self.selection, &mut presses, self.colors)?;
      }
      picker.draw_head(&self.groups, &self.selection, &mut presses, self.colors)?;
      picker.draw_list(
         false,
         &self.groups,
         &self.selection,
         &mut presses,
         self.colors,
      )
   }

   fn destination_changed(&mut self, list: bool) -> Drawn<()> {
      if let Some(Body::Destination(ui)) = &mut self.parts {
         let needed = self.selection.counts();
         let picked = self.destination.as_ref();
         let mut presses = Presses(&mut self.presses);
         if list {
            ui.draw_list(
               false,
               &self.groups,
               picked,
               needed,
               &mut presses,
               self.colors,
            )?;
         }
         ui.draw_side(
            &self.groups,
            picked,
            needed,
            &self.choices,
            &mut presses,
            self.colors,
         )?;
      }
      self.draw_frame()
   }

   fn press_tile(&mut self, group: usize, index: usize) -> Drawn<()> {
      let Some(Body::Picker(picker)) = &mut self.parts else {
         return Ok(());
      };
      let Some(item) = self
         .groups
         .get(group)
         .and_then(|group| group.items(picker.tab)?.get(index))
         .cloned()
      else {
         return Ok(());
      };
      picker.inspected = Some(item.clone());
      if selectable(&item) {
         let range = picker
            .anchor
            .filter(|&anchor| anchor != item.id && keys_held().is_some_and(|keys| keys.shift))
            .and_then(|anchor| {
               let order = picker.shown(&self.groups).collect::<Vec<_>>();
               let at = |id: u64| order.iter().position(|item| item.id == id);
               let (from, to) = (at(anchor)?, at(item.id)?);
               let on = self.selection.has(anchor);
               let items = order[from.min(to)..=from.max(to)]
                  .iter()
                  .map(|&item| item.clone())
                  .collect::<Vec<_>>();
               Some((items, on))
            });
         if let Some((items, on)) = range {
            self.selection.set_many(&items, on);
         } else {
            let on = !self.selection.has(item.id);
            picker.anchor = Some(item.id);
            self.selection.set_many(&[item], on);
         }
      }
      self.ticks_changed()
   }

   /// Ticks everything in `items`, or unticks it when it all was.
   fn flip(&mut self, items: &[Item]) -> Drawn<()> {
      let all = !items.is_empty() && items.iter().all(|item| self.selection.has(item.id));
      self.selection.set_many(items, !all);
      self.ticks_changed()
   }

   fn press(&mut self, press: Press) -> Drawn<()> {
      match press {
         Press::Tab(tab) => {
            let Some(Body::Picker(picker)) = &mut self.parts else {
               return Ok(());
            };
            if picker.tab == tab {
               return Ok(());
            }
            picker.tab = tab;
            picker.expanded.clear();
            picker.search.update(&Component::Input(Input {
               initial:     String::new(),
               placeholder: tab.placeholder().to_owned(),
               style:       InputStyle::Search,
               multiline:   false,
            }))?;
            let focus = picker.active.or(self.focus);
            self.results_changed(focus)
         },
         Press::Filter(filter) => {
            let Some(Body::Picker(picker)) = &mut self.parts else {
               return Ok(());
            };
            picker.filter = filter;
            let focus = picker.active;
            self.results_changed(focus)
         },
         Press::ClearSearch => {
            let Some(Body::Picker(picker)) = &mut self.parts else {
               return Ok(());
            };
            picker.search.set_input("");
            picker.query.clear();
            self.results_changed(None)
         },
         Press::SelectShown => {
            let Some(Body::Picker(picker)) = &self.parts else {
               return Ok(());
            };
            let items = picker.shown(&self.groups).cloned().collect::<Vec<_>>();
            self.flip(&items)
         },
         Press::SelectSection(id) => {
            let Some(Body::Picker(picker)) = &self.parts else {
               return Ok(());
            };
            let items = picker
               .sections
               .iter()
               .find(|section| self.groups[section.group].id == id)
               .into_iter()
               .flat_map(|section| picker.section_items(section, &self.groups))
               .cloned()
               .collect::<Vec<_>>();
            self.flip(&items)
         },
         Press::Jump(id) => {
            let Some(Body::Picker(picker)) = &mut self.parts else {
               return Ok(());
            };
            picker.active = Some(id);
            picker.update_rail(&self.groups, &self.selection, self.colors)?;
            picker.draw_list(
               true,
               &self.groups,
               &self.selection,
               &mut Presses(&mut self.presses),
               self.colors,
            )
         },
         Press::Collapse(id) => {
            let Some(Body::Picker(picker)) = &mut self.parts else {
               return Ok(());
            };
            picker.expanded.remove(&id);
            picker.collapsed.insert(id);
            self.list_changed()
         },
         Press::Expand(id) => {
            let Some(Body::Picker(picker)) = &mut self.parts else {
               return Ok(());
            };
            picker.collapsed.remove(&id);
            picker.expanded.insert(id);
            self.list_changed()
         },
         Press::Tile { group, index } => self.press_tile(group, index),
         Press::ClearSelection => {
            self.selection = Selection::default();
            self.ticks_changed()
         },
         Press::Next if !self.selection.items.is_empty() => self.go(Step::Destination),
         Press::Back => self.go(Step::Pick),
         Press::PickNew => {
            if !matches!(self.destination, Some(Destination::New(_))) {
               self.destination = Some(Destination::New(self.choices.base_name.clone()));
               self.destination_changed(true)?;
            }
            Ok(())
         },
         Press::PickServer(id) => {
            self.destination = Some(Destination::Server(id));
            self.destination_changed(true)
         },
         Press::Skip => {
            self.choices.skip = !self.choices.skip;
            self.destination_changed(false)
         },
         Press::Overflow => {
            self.choices.overflow = !self.choices.overflow;
            self.destination_changed(false)
         },
         _ => Ok(()),
      }
   }

   fn typed(&mut self, tag: u32, value: String) -> Drawn<()> {
      match (tag, &mut self.parts) {
         (TAG_SEARCH, Some(Body::Picker(picker))) => {
            // A box told to clear answers with the text it was given.
            if picker.query == value {
               return Ok(());
            }
            picker.query = value;
            self.results_changed(None)
         },
         (TAG_DEST_SEARCH, Some(Body::Destination(ui))) => {
            ui.filter = value;
            ui.draw_list(
               true,
               &self.groups,
               self.destination.as_ref(),
               self.selection.counts(),
               &mut Presses(&mut self.presses),
               self.colors,
            )
         },
         (TAG_NEW_NAME, Some(Body::Destination(ui))) => {
            if let Some(Destination::New(name)) = &mut self.destination {
               *name = fit(name, &value, MAX_NAME);
               if *name != value
                  && let Some(field) = &ui.name
               {
                  field.set_input(name);
               }
            }
            self.draw_frame()
         },
         (TAG_EXTRA_NAME, Some(Body::Destination(ui))) => {
            let name = &mut self.choices.base_name;
            *name = fit(name, &value, MAX_EXTRA_NAME);
            if *name != value
               && let Some(field) = &ui.extra
            {
               field.set_input(name);
            }
            Ok(())
         },
         _ => Ok(()),
      }
   }

   /// Back to the first step with nothing picked, on the servers the window
   /// has. Those the last clone filled hold something else now.
   fn restart(&mut self) -> Drawn<()> {
      self.restarting = false;
      JOB.with_borrow(|job| {
         for server in job.iter().flat_map(|job| &job.filled) {
            if let Some(group) = self.groups.iter_mut().find(|group| group.id == server.id) {
               group.slots = None;
            } else {
               self.groups.push(Group {
                  eligible: true,
                  emojis: Some(Vec::new()),
                  stickers: Some(Vec::new()),
                  ..Group::new(server.id, server.name.clone())
               });
            }
         }
      });
      self.selection = Selection::default();
      self.destination = None;
      self.go(Step::Pick)
   }

   /// Shows what a server's slots turned out to be, in its row alone.
   fn slots_learned(&mut self, id: u64) -> Drawn<()> {
      let Some(Body::Destination(ui)) = &mut self.parts else {
         return Ok(());
      };
      let slots = self
         .groups
         .iter()
         .find(|group| group.id == id)
         .and_then(|group| group.slots.as_ref());
      if let Some(slots) = slots
         && let Some(words) = ui.pills.get_mut(&id)
      {
         words.show(Some(pills(slots, self.selection.counts(), self.colors)?));
      }
      if self.destination == Some(Destination::Server(id)) {
         return self.destination_changed(false);
      }
      Ok(())
   }

   /// What Start Cloning starts, when it may.
   fn job_plan(&self) -> Option<JobPlan> {
      let target = match self.destination.as_ref()? {
         Destination::New(name) => {
            let name = sanitize_server_name(name);
            if name.chars().count() < 2 {
               return None;
            }
            Target::New(name)
         },
         Destination::Server(id) => Target::Existing(*id),
      };
      let mut items = self.selection.items.clone();
      if items.is_empty() {
         return None;
      }
      // One kind after the other, so each server's slots fill up in turn.
      items.sort_by_key(Item::slot);
      Some(JobPlan {
         items,
         target,
         base_name: self.choices.base_name.clone(),
         skip: self.choices.skip,
         overflow: self.choices.overflow,
         max_overflow: self.choices.max_overflow,
         delay_ms: self.choices.delay_ms,
      })
   }
}

/// Runs `change` on the open window, and answers `None` without one.
fn with_view<T>(change: impl FnOnce(&mut View) -> T) -> Option<T> {
   VIEW.with_borrow_mut(|view| view.as_mut().map(change))
}

fn redraw(change: impl FnOnce(&mut View) -> Drawn<()>) {
   if let Some(Err(err)) = with_view(change) {
      write(
         Level::Warn,
         &format!("the window can't be drawn: {}", err.name()),
      );
   }
}

fn close() {
   let old = VIEW.take();
   drop(old);
}

/// Shows how far the clone is, when the window is on it.
pub fn job_changed() {
   redraw(|view| {
      let Some(Body::Progress(ui)) = &mut view.parts else {
         return Ok(());
      };
      let ended = JOB.with_borrow(|job| {
         let Some(job) = job.as_ref() else {
            return Ok(false);
         };
         ui.update(job, &mut Presses(&mut view.presses), view.colors)?;
         let ended = ui.running && !job.running();
         ui.running = job.running();
         Ok::<_, UiError>(ended)
      })?;
      if ended {
         view.draw_frame()?;
      }
      Ok(())
   });
}

pub fn show_progress() {
   redraw(|view| view.go(Step::Progress));
}

/// Takes a setting changed on the settings page over to an open window.
pub fn follow_setting(key: OptionsKey, options: &Options) {
   redraw(|view| {
      match key {
         OptionsKey::SkipDuplicates if view.choices.skip != options.skip_duplicates => {
            view.choices.skip = options.skip_duplicates;
         },
         OptionsKey::CreateOverflowServers
            if view.choices.overflow != options.create_overflow_servers =>
         {
            view.choices.overflow = options.create_overflow_servers;
         },
         OptionsKey::GlassMode => {
            let colors = colors(options.glass_mode, view.light);
            if std::ptr::eq(colors, view.colors) {
               return Ok(());
            }
            view.colors = colors;
            return view.draw_step(true);
         },
         _ => return Ok(()),
      }
      if view.step == Step::Destination {
         view.destination_changed(false)?;
      }
      Ok(())
   });
}

/// Whether the account's theme is the light one: `appearance.theme` in
/// Discord's `PreloadedUserSettings`.
async fn light_theme() -> bool {
   const APPEARANCE: u64 = 13;
   const THEME: u64 = 1;
   const LIGHT: u64 = 2;
   let Ok(found) = sql(USER_SETTINGS.to_owned(), Vec::new()).await else {
      return false;
   };
   let Some(Stored::Blob(proto)) = found.rows.first().and_then(|row| row.first()) else {
      return false;
   };
   proto_field(proto, APPEARANCE)
      .and_then(|(_, appearance)| proto_field(appearance, THEME))
      .is_some_and(|(theme, _)| theme == LIGHT)
}

fn varint(proto: &mut &[u8]) -> Option<u64> {
   let mut value = 0;
   for shift in (0..64).step_by(7) {
      let (&byte, rest) = proto.split_first()?;
      *proto = rest;
      value |= u64::from(byte & 0x7F) << shift;
      if byte < 0x80 {
         return Some(value);
      }
   }
   None
}

/// The field `number` of a protobuf message: its number, or its length and
/// bytes. The last one counts when it is there more than once.
fn proto_field(mut proto: &[u8], number: u64) -> Option<(u64, &[u8])> {
   let mut found = None;
   while !proto.is_empty() {
      let key = varint(&mut proto)?;
      let (value, length) = match key & 7 {
         0 => (varint(&mut proto)?, 0),
         1 => (0, 8),
         5 => (0, 4),
         2 => {
            let length = varint(&mut proto)?;
            (length, usize::try_from(length).ok()?)
         },
         _ => return None,
      };
      let (bytes, rest) = proto.split_at_checked(length)?;
      proto = rest;
      if key >> 3 == number {
         found = Some((value, bytes));
      }
   }
   found
}

fn colors(mode: GlassMode, light: bool) -> &'static Colors {
   let glass = match mode {
      GlassMode::On => true,
      GlassMode::Off => false,
      // Only what Cindercord itself put behind Discord can be seen here.
      GlassMode::Auto => {
         call(Surface::Backdrop.name(), BackdropOp::State.name(), "{}")
            .ok()
            .and_then(|state| Json::parse(&state))
            .is_some_and(|state| {
               state
                  .get("wallpaper")
                  .is_some_and(|wallpaper| wallpaper.kind() == Kind::Text)
                  || state
                     .get("material")
                     .and_then(|material| material.text())
                     .is_some_and(|material| material != "none")
            })
      },
   };
   match (glass, light) {
      (false, _) => &SOLID,
      (true, false) => &GLASS,
      (true, true) => &GLASS_LIGHT,
   }
}

fn show(
   groups: Vec<Group>,
   focus: Option<u64>,
   selected: &[Item],
   step: Step,
   light: bool,
) -> Drawn<()> {
   let tag = next_tag();
   let root = Node::create_box(tag, &column(16))?;
   // The root's first child is drawn in the title's place, edge to edge.
   let head = boxed(&BoxStyle {
      padding: (24, 0),
      ..column(4)
   })?;
   head.insert(&text("Clone Expressions", 20, 600, "text-strong")?, None);
   let subtitle = text("", 14, 400, "text-subtle")?;
   head.insert(&subtitle, None);
   root.insert(&head, None);
   let body = boxed(&column(0))?;
   root.insert(&body, None);
   let footer = boxed(&row(8))?;
   // An open window goes before the next one is up.
   close();
   let mounted = open_wide_dialog(
      &Dialog {
         title:    String::new(),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      Some(&footer),
   )?;
   let mut selection = Selection::default();
   selection.set_many(selected, true);
   let first = if !selected.is_empty() && selected.iter().all(|item| item.sticker.is_some()) {
      Tab::Stickers
   } else {
      Tab::Emoji
   };
   let mut view = View {
      first,
      tag,
      _mounted: mounted,
      _root: root,
      subtitle,
      footer: Slot::new(footer),
      body: Slot::new(body),
      step,
      parts: None,
      groups,
      focus,
      selection,
      destination: None,
      choices: Choices::load(),
      colors: colors(Options::load().glass_mode, light),
      light,
      learning: false,
      restarting: false,
      presses: HashMap::new(),
   };
   view.draw_step(false)?;
   VIEW.set(Some(view));
   Ok(())
}

/// Opens the window. While a clone runs it shows that one, whatever was asked.
pub async fn open(start: Start) -> Result<(), String> {
   let failed = |err: UiError| err.name().to_owned();
   let light = light_theme().await;
   if job_running() || matches!(start, Start::Progress) {
      return show(Vec::new(), None, &[], Step::Progress, light).map_err(failed);
   }
   let mut groups = load_groups().await?;
   let (focus, selected, step) = match start {
      Start::Pick(id) => {
         preload(&mut groups, id).await?;
         (Some(id), Vec::new(), Step::Pick)
      },
      Start::Everything(id) => {
         preload(&mut groups, id).await?;
         let group = groups.iter().find(|group| group.id == id);
         let items = group
            .into_iter()
            .flat_map(|group| [&group.emojis, &group.stickers])
            .flatten()
            .flatten()
            .cloned()
            .collect();
         (Some(id), items, Step::Destination)
      },
      Start::Message { items, pick } => {
         let items = resolved(&groups, items).await;
         let items = with_extras(&mut groups, items);
         if items.is_empty() && !pick {
            return Ok(());
         }
         let step = if pick { Step::Pick } else { Step::Destination };
         (items.first().and_then(|item| item.guild), items, step)
      },
      Start::Progress => (None, Vec::new(), Step::Progress),
   };
   show(groups, focus, &selected, step, light).map_err(failed)?;
   learn_all().await;
   Ok(())
}

/// The stickers in `items` with what a message leaves out of them, unless one
/// of `groups` has them. One that can't be read is dropped.
async fn resolved(groups: &[Group], items: Vec<Item>) -> Vec<Item> {
   let known = groups
      .iter()
      .flat_map(|group| group.stickers.iter().flatten())
      .map(|item| item.id)
      .collect::<HashSet<_>>();
   let mut out = Vec::with_capacity(items.len());
   for item in items {
      if item.sticker.is_none() || known.contains(&item.id) {
         out.push(item);
         continue;
      }
      let path = format!("/stickers/{}", item.id);
      let why = match api(Call::Get(&path), false).await {
         Ok(sticker) => {
            if let Some(sticker) = sticker_item(&sticker, None) {
               out.push(sticker);
               continue;
            }
            "no sticker in the answer".to_owned()
         },
         Err(err) => err.message,
      };
      write(
         Level::Warn,
         &format!("couldn't read sticker {}: {why}", item.id),
      );
      show_toast("Couldn't load that sticker", ToastKind::Critical);
   }
   out
}

/// The items as their servers list them, and a group of those from servers the
/// account is not in.
fn with_extras(groups: &mut Vec<Group>, items: Vec<Item>) -> Vec<Item> {
   let known = groups
      .iter()
      .flat_map(|group| [&group.emojis, &group.stickers])
      .flatten()
      .flatten()
      .map(|item| (item.id, item))
      .collect::<HashMap<_, _>>();
   let mut unknown = Vec::new();
   let items = items
      .into_iter()
      .map(|item| {
         if let Some(&known) = known.get(&item.id) {
            return known.clone();
         }
         unknown.push(item.clone());
         item
      })
      .collect();
   if !unknown.is_empty() {
      let mut extras = Group::new(EXTRAS, EXTRAS_NAME.to_owned());
      let (stickers, emojis) = unknown.into_iter().partition(|item| item.sticker.is_some());
      extras.emojis = Some(emojis);
      extras.stickers = Some(stickers);
      groups.insert(0, extras);
   }
   items
}

pub async fn event(tag: u32, event: Event) {
   match event {
      Event::Dismissed => {
         if with_view(|view| view.tag == tag) == Some(true) {
            close();
         }
      },
      Event::Input(value) | Event::Submit(value) => redraw(|view| view.typed(tag, value)),
      Event::Toggled(on) => {
         redraw(|view| {
            match tag {
               TAG_SKIP => view.choices.skip = on,
               TAG_OVERFLOW => view.choices.overflow = on,
               _ => return Ok(()),
            }
            view.destination_changed(false)
         });
      },
      Event::Press => {
         let press = with_view(|view| view.presses.get(&tag).map(|(_, press)| *press)).flatten();
         if let Some(press) = press {
            pressed(press).await;
         }
      },
      Event::Opened(_) => {},
   }
}

async fn pressed(press: Press) {
   match press {
      Press::Close => close(),
      Press::CancelClone => cancel_job(),
      Press::Load(id) => load(id).await,
      Press::Start => {
         if job_running() {
            show_toast("A clone is already running", ToastKind::Critical);
            return;
         }
         if let Some(plan) = with_view(|view| view.job_plan()).flatten() {
            with_view(|view| view.choices.save());
            start_job(plan).await;
         }
      },
      Press::Restart => restart().await,
      Press::Next => {
         redraw(|view| {
            for group in &mut view.groups {
               group.unread = false;
            }
            view.press(press)
         });
         learn_all().await;
      },
      Press::PickServer(id) => {
         redraw(|view| {
            // Another press asks again.
            if let Some(group) = view.groups.iter_mut().find(|group| group.id == id) {
               group.unread = false;
            }
            view.press(press)
         });
         learn_slots(id).await;
      },
      Press::GoTo(id) => go_to(id).await,
      press => redraw(|view| view.press(press)),
   }
}

/// Clone More. A window opened on a clone's progress has no servers yet, and
/// loads them first.
async fn restart() {
   let waits = with_view(|view| {
      if view.step != Step::Progress || view.restarting {
         return None;
      }
      view.restarting = view.groups.is_empty();
      Some((view.tag, view.restarting))
   });
   let Some((tag, loads)) = waits.flatten() else {
      return;
   };
   if !loads {
      redraw(View::restart);
      return;
   }
   redraw(View::draw_frame);
   let loaded = load_groups().await;
   // The window may be closed by now, and another one open.
   if with_view(|view| view.tag == tag) != Some(true) {
      return;
   }
   match loaded {
      Ok(groups) => {
         redraw(|view| {
            view.groups = groups;
            view.restart()
         });
      },
      Err(err) => {
         redraw(|view| {
            view.restarting = false;
            view.draw_frame()
         });
         show_toast(
            &format!("Couldn't open the cloner: {err}"),
            ToastKind::Critical,
         );
      },
   }
}

/// Opens the server's first text channel, as Discord takes no link to a server
/// alone.
async fn go_to(guild: u64) {
   let found = sql(
      "SELECT substr(k, -20) FROM channels WHERE k LIKE ? AND json_extract(CAST(v AS TEXT), \
       '$.type') IN (0, 5) ORDER BY json_extract(CAST(v AS TEXT), '$.position') LIMIT 1"
         .to_owned(),
      vec![format!("{guild:020}:%")],
   )
   .await;
   let channel = found.ok().and_then(|found| {
      stored_text(found.rows.first()?.first()?)?
         .parse::<u64>()
         .ok()
   });
   let opened = channel
      .is_some_and(|channel| open_url(&format!("discord://-/channels/{guild}/{channel}")).is_ok());
   if opened {
      close();
   } else {
      show_toast("Couldn't open that server", ToastKind::Critical);
   }
}

// ---------------------------------------------------------------------------
// The servers
// ---------------------------------------------------------------------------

fn stored_text(cell: &Stored) -> Option<String> {
   match cell {
      Stored::Text(text) => Some(text.clone()),
      Stored::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      _ => None,
   }
}

fn array(value: Option<&Json>) -> Option<Vec<Json>> {
   value
      .filter(|value| value.kind() == Kind::Array)
      .map(|value| value.items())
}

/// What decides how much a server holds.
struct Boosts<'j> {
   tier:     i64,
   features: Option<&'j Json>,
   premium:  Option<&'j Json>,
}

fn slots(emojis: &[Json], stickers: usize, boosts: &Boosts<'_>) -> Slots {
   let mut used = [0; 3];
   for emoji in emojis {
      let flag = |key: &str| emoji.get(key).and_then(|flag| flag.boolean()) == Some(true);
      if !flag("managed") {
         used[usize::from(flag("animated"))] += 1;
      }
   }
   used[2] = u32::try_from(stickers).unwrap_or(u32::MAX);
   let emoji = emoji_slots(
      boosts.tier,
      has_feature(boosts.features, "MORE_EMOJI"),
      additional_emoji(boosts.premium),
   );
   let stickers = match boosts.tier {
      3 if has_feature(boosts.features, "MORE_STICKERS") => 120,
      1 => 15,
      2 => 30,
      3 => 60,
      _ => 5,
   };
   Slots {
      used,
      max: [emoji, emoji, stickers],
   }
}

/// The answer to `query`, which reads the tables Discord keeps emojis and
/// stickers in, or to `old` on a build that has them in the server's row.
async fn sql_or_old(query: &str, old: &str) -> Result<Rows, String> {
   match sql(query.to_owned(), Vec::new()).await {
      Ok(found) => Ok(found),
      Err(_) => sql(old.to_owned(), Vec::new()).await,
   }
}

/// The servers as the client keeps them, with what they hold.
async fn saved_groups() -> HashMap<u64, Group> {
   const PARTS: &str = "json_extract(CAST(v AS TEXT), '$.properties.name', '$.properties.icon', \
                        '$.emojis', '$.stickers', '$.properties.premium_tier', \
                        '$.properties.features', '$.premium_features', \
                        '$.properties.premium_features')";
   let found = sql_or_old(
      &format!(
         "SELECT k, {PARTS}, (SELECT CAST(e.v AS TEXT) FROM guild_emojis AS e WHERE e.k = \
          guilds.k), (SELECT CAST(s.v AS TEXT) FROM guild_stickers AS s WHERE s.k = guilds.k) \
          FROM guilds"
      ),
      &format!("SELECT k, {PARTS} FROM guilds"),
   )
   .await;
   let rows = match found {
      Ok(found) => found.rows,
      Err(err) => {
         write(Level::Info, &format!("no saved servers: {err}"));
         return HashMap::new();
      },
   };
   rows
      .iter()
      .filter_map(|row| {
         let id = match row.first()? {
            Stored::Integer(id) => id.cast_unsigned(),
            cell => stored_text(cell)?.parse().ok()?,
         };
         let kept = array(Json::parse(&stored_text(row.get(1)?)?).as_ref())?;
         let part = |at: usize| kept.get(at).filter(|part| part.kind() != Kind::Null);
         let mut group = Group::new(id, part(0)?.text()?);
         group.icon = part(1).and_then(|icon| icon.text());
         let own = |at: usize| array(Json::parse(&stored_text(row.get(at)?)?).as_ref());
         // The row's own list is always empty where there is a table for it.
         let emojis = if row.len() > 2 {
            own(2).or_else(|| array(part(2)).filter(|emojis| !emojis.is_empty()))
         } else {
            array(part(2))
         };
         // The client keeps an empty list for stickers it has not asked for.
         let stickers = own(3)
            .or_else(|| array(part(3)))
            .filter(|stickers| !stickers.is_empty());
         if let Some(emojis) = &emojis {
            group.slots = Some(slots(
               emojis,
               stickers.as_ref().map_or(0, Vec::len),
               &Boosts {
                  tier:     part(4).and_then(|tier| tier.integer()).unwrap_or(0),
                  features: part(5),
                  premium:  part(6).or_else(|| part(7)),
               },
            ));
         }
         group.emojis = emojis.map(|emojis| {
            emojis
               .iter()
               .filter_map(|emoji| emoji_item(emoji, Some(id)))
               .collect()
         });
         group.stickers = stickers.map(|stickers| {
            stickers
               .iter()
               .filter_map(|sticker| sticker_item(sticker, Some(id)))
               .collect()
         });
         Some((id, group))
      })
      .collect()
}

/// The servers in the order of the server list, as far as the client keeps it.
async fn server_order() -> Vec<u64> {
   let found = sql(
      "SELECT CAST(v AS TEXT) FROM user_settings_proto WHERE k = ?".to_owned(),
      vec!["settings.v2".to_owned()],
   )
   .await;
   let settings = found
      .ok()
      .and_then(|found| Json::parse(&stored_text(found.rows.first()?.first()?)?));
   let Some(list) = settings.and_then(|settings| settings.get("guild_folders")) else {
      return Vec::new();
   };
   list
      .get("folders")
      .unwrap_or(list)
      .items()
      .iter()
      .filter_map(|folder| folder.get("guild_ids"))
      .flat_map(|ids| ids.items())
      .filter_map(|id| {
         id.integer()
            .map(i64::cast_unsigned)
            .or_else(|| id.unsigned())
      })
      .collect()
}

async fn load_groups() -> Result<Vec<Group>, String> {
   let mut saved = saved_groups().await;
   let order = server_order().await;
   let listed = api(Call::Get("/users/@me/guilds?limit=200"), false)
      .await
      .map_err(|err| err.message)?;
   let mut groups = Vec::new();
   for guild in listed.items() {
      let Some(id) = guild.get("id").and_then(|id| id.unsigned()) else {
         continue;
      };
      let words = |key: &str| guild.get(key).and_then(|value| value.text());
      let name = words("name").unwrap_or_else(|| id.to_string());
      let mut group = saved
         .remove(&id)
         .unwrap_or_else(|| Group::new(id, name.clone()));
      group.name = name;
      group.icon = words("icon");
      let permissions = guild
         .get("permissions")
         .and_then(|permissions| permissions.unsigned())
         .unwrap_or(0);
      group.eligible = guild.get("owner").and_then(|owner| owner.boolean()) == Some(true)
         || permissions & (PERM_ADMINISTRATOR | PERM_CREATE_GUILD_EXPRESSIONS) != 0;
      groups.push(group);
   }
   let mut rest = saved.into_values().collect::<Vec<_>>();
   rest.sort_by_key(|group| group.id);
   groups.extend(rest);
   let place = order
      .into_iter()
      .zip(0_usize..)
      .collect::<HashMap<u64, usize>>();
   groups.sort_by_key(|group| place.get(&group.id).copied().unwrap_or(usize::MAX));
   for group in &groups {
      if let Some(emojis) = &group.emojis {
         remember(&group.name, emojis.iter().map(|emoji| emoji.id));
      }
   }
   Ok(groups)
}

async fn fetch_items(id: u64, tab: Tab) -> Result<Vec<Item>, String> {
   let list = api(
      Call::Get(&format!("/guilds/{id}/{}", tab.noun())),
      false,
   )
   .await
   .map_err(|err| err.message)?;
   let read = match tab {
      Tab::Emoji => emoji_item,
      Tab::Stickers => sticker_item,
   };
   Ok(list
      .items()
      .iter()
      .filter_map(|item| read(item, Some(id)))
      .collect())
}

/// Has the server the window opens on whole, as the others wait for a press on
/// Load.
async fn preload(groups: &mut Vec<Group>, id: u64) -> Result<(), String> {
   let at = groups
      .iter()
      .position(|group| group.id == id)
      .unwrap_or_else(|| {
         groups.push(Group::new(id, id.to_string()));
         groups.len() - 1
      });
   let group = &mut groups[at];
   if group.emojis.is_none() {
      let emojis = fetch_items(id, Tab::Emoji).await?;
      remember(&group.name, emojis.iter().map(|emoji| emoji.id));
      group.emojis = Some(emojis);
   }
   if group.stickers.is_none() {
      match fetch_items(id, Tab::Stickers).await {
         Ok(stickers) => group.stickers = Some(stickers),
         Err(err) => {
            write(
               Level::Warn,
               &format!("couldn't preload stickers for {id}: {err}"),
            );
            show_toast("Couldn't load that server's stickers", ToastKind::Critical);
         },
      }
   }
   Ok(())
}

async fn load(id: u64) {
   let tab = with_view(|view| {
      let Some(Body::Picker(picker)) = &view.parts else {
         return None;
      };
      let tab = picker.tab;
      let group = view.groups.iter_mut().find(|group| group.id == id)?;
      if group.loading.is_some() {
         return None;
      }
      group.loading = Some(tab);
      Some(tab)
   })
   .flatten();
   let Some(tab) = tab else {
      return;
   };
   redraw(View::list_changed);
   let loaded = fetch_items(id, tab).await;
   if let Err(err) = &loaded {
      write(
         Level::Warn,
         &format!("couldn't load {} for {id}: {err}", tab.noun()),
      );
      show_toast(
         &format!("Couldn't load that server's {}", tab.noun()),
         ToastKind::Critical,
      );
   }
   redraw(|view| {
      if let Some(group) = view.groups.iter_mut().find(|group| group.id == id) {
         group.loading = None;
         if let Ok(items) = loaded {
            match tab {
               Tab::Emoji => {
                  remember(&group.name, items.iter().map(|emoji| emoji.id));
                  group.emojis = Some(items);
               },
               Tab::Stickers => group.stickers = Some(items),
            }
         }
      }
      view.list_changed()
   });
}

/// Asks how full a server is when the client doesn't keep it. False when
/// Discord can't be reached.
async fn learn_slots(id: u64) -> bool {
   let unknown = with_view(|view| {
      let group = view
         .groups
         .iter_mut()
         .find(|group| group.id == id && group.slots.is_none() && !group.asking)?;
      group.asking = true;
      Some(view.tag)
   });
   let Some(tag) = unknown.flatten() else {
      return true;
   };
   let answer = api(Call::Get(&format!("/guilds/{id}")), false).await;
   let reached = !matches!(&answer, Err(err) if err.status.is_none());
   let found = match answer {
      Ok(guild) => {
         let emojis = array(guild.get("emojis").as_ref()).unwrap_or_default();
         let stickers = array(guild.get("stickers").as_ref()).map_or(0, |stickers| stickers.len());
         let features = guild.get("features");
         let premium = guild.get("premium_features");
         Some(slots(&emojis, stickers, &Boosts {
            tier:     guild
               .get("premium_tier")
               .and_then(|tier| tier.integer())
               .unwrap_or(0),
            features: features.as_ref(),
            premium:  premium.as_ref(),
         }))
      },
      Err(err) => {
         write(
            Level::Warn,
            &format!("couldn't read server {id}: {}", err.message),
         );
         None
      },
   };
   redraw(|view| {
      if view.tag != tag {
         return Ok(());
      }
      if let Some(group) = view.groups.iter_mut().find(|group| group.id == id) {
         group.asking = false;
         group.unread = found.is_none();
         group.slots = found;
      }
      view.slots_learned(id)
   });
   reached
}

/// Asks for the slots of every server that can be picked, one after the other
/// and only while the window is on that step.
async fn learn_all() {
   let start = with_view(|view| {
      let first = view.step == Step::Destination && !view.learning;
      view.learning |= first;
      first.then_some(view.tag)
   });
   let Some(tag) = start.flatten() else {
      return;
   };
   loop {
      let next = with_view(|view| {
         if view.tag != tag {
            return None;
         }
         let next = view
            .groups
            .iter()
            .filter(|_| view.step == Step::Destination)
            .find(|group| group.eligible && group.slots.is_none() && !group.asking && !group.unread)
            .map(|group| group.id);
         view.learning = next.is_some();
         next
      });
      let Some(id) = next.flatten() else {
         return;
      };
      if !learn_slots(id).await {
         with_view(|view| {
            if view.tag == tag {
               view.learning = false;
            }
         });
         return;
      }
   }
}

// ---------------------------------------------------------------------------
// Where an emoji is from
// ---------------------------------------------------------------------------

/// Notes the server of `emojis`, for the message menu, which can't wait for it.
fn remember(server: &str, emojis: impl IntoIterator<Item = u64>) {
   let server = Rc::<str>::from(server);
   SOURCES.with_borrow_mut(|sources| {
      sources.extend(emojis.into_iter().map(|id| (id, Rc::clone(&server))));
   });
}

/// The name of the server the emoji is from, when the client knows it.
pub fn source_name(emoji: u64) -> Option<Rc<str>> {
   SOURCES.with_borrow(|sources| sources.get(&emoji).cloned())
}

/// Notes the server of every emoji the client keeps.
pub async fn learn_sources() {
   SOURCES.take();
   let found = sql_or_old(
      "SELECT json_extract(CAST(g.v AS TEXT), '$.properties.name'), (SELECT \
       group_concat(json_extract(value, '$.id')) FROM json_each(CAST(e.v AS TEXT))) FROM guilds \
       AS g JOIN guild_emojis AS e ON e.k = g.k",
      "SELECT json_extract(CAST(v AS TEXT), '$.properties.name'), (SELECT \
       group_concat(json_extract(value, '$.id')) FROM json_each(CAST(v AS TEXT), '$.emojis')) \
       FROM guilds",
   )
   .await;
   for row in found.iter().flat_map(|found| &found.rows) {
      if let (Some(name), Some(ids)) = (
         row.first().and_then(stored_text),
         row.get(1).and_then(stored_text),
      ) {
         remember(&name, ids.split(',').filter_map(|id| id.parse().ok()));
      }
   }
}
