//! The cloner's window: picking sounds, choosing where they go, and the clone
//! at work.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::{
      HashSet,
      VecDeque,
   },
};

use crate::{
   CloneOptions,
   DEFAULTS_SOURCE,
   Item,
   JOB,
   Job,
   LogEntry,
   NEW_GUILD_SOUND_SLOTS,
   Outcome,
   PICKED_TITLE,
   Reached,
   SAVING,
   Status,
   Target,
   Verb,
   api,
   cancel_job,
   emoji_url,
   exports::sunbird::plugin::ui_handler::Event,
   job_running,
   library::{
      self,
      Group,
      Guild,
   },
   plural,
   preview_volume,
   previewed,
   run_job,
   sanitize_server_name,
   save_sounds,
   set_preview_volume,
   stop_preview,
   sunbird::plugin::{
      host::{
         now,
         sleep,
      },
      json::Value as Json,
      log::{
         Level,
         write,
      },
      stores::{
         Cell as Stored,
         sql,
      },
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
         Slider,
         SliderMark,
         Toggle,
         UiError,
         open_url,
         open_wide_dialog,
      },
   },
   toggle_preview,
};

const TAG_INERT: u32 = 0;
const TAG_SEARCH: u32 = 20;
const TAG_SELECT: u32 = 21;
const TAG_CLEAR: u32 = 22;
const TAG_SAVE: u32 = 23;
const TAG_VOLUME: u32 = 24;
const TAG_FILTER: u32 = 25;
const TAG_CREATE: u32 = 26;
const TAG_SERVER_NAME: u32 = 27;
const TAG_SKIP: u32 = 28;
const TAG_EMOJIS: u32 = 29;
const TAG_OVERFLOW: u32 = 30;
const TAG_OVERFLOW_NAME: u32 = 31;
const TAG_LEFT: u32 = 32;
const TAG_RIGHT: u32 = 33;
/// Every window's root has a tag of its own, so closing one that was replaced
/// doesn't close the next.
const TAG_WINDOWS: u32 = 1_000;
/// Entry `n` of a list is the list's base plus `n`.
const TAG_GROUPS: u32 = 10_000;
const TAG_SERVERS: u32 = 20_000;
const TAG_REACHED: u32 = 30_000;
const TAG_TILES: u32 = 100_000;
const TAG_PLAYS: u32 = 200_000;
const TAG_SAVES: u32 = 300_000;

/// The original's steps are `min(64vh, 620px)` tall. The lists grow to that and
/// the host keeps them inside the window, whose height a plugin can't ask for,
/// so a step is only held to what the smallest usual window has room for.
const STEP_HEIGHT: u32 = 620;
const STEP_LEAST: u32 = 460;
/// The least a clone's progress takes, and its log of that.
const PROGRESS_HEIGHT: u32 = 360;
const LOG_LEAST: u32 = 250;
const LOG_HEIGHT: u32 = 445;
/// The columns the original's 190px tiles come to in Discord's widest dialog.
const COLUMNS: usize = 4;
/// Tiles drawn in one go. A search can match every sound of every server, so
/// the rest follow in goes of as many.
const TILES_AT_ONCE: usize = 400;
/// How long the client gets between two goes, in milliseconds.
const DRAW_PAUSE: u32 = 30;
const SHOWN_LOG_LINES: usize = 300;
/// Presses this soon after the buttons changed were meant for the old ones.
const GUARD: u64 = 400;

const TEXT: &str = "text-default";
const MUTED: &str = "text-muted";
const GREEN: &str = "text-feedback-positive";
const YELLOW: &str = "text-feedback-warning";
const RED: &str = "text-feedback-critical";
const BRAND: &str = "background-brand";
const WHITE: &str = "#ffffff";
const SURFACE: &str = "background-base-low";
const RAIL: &str = "background-base-lower";
const HOVER: &str = "background-modifier-hover";
const ACTIVE: &str = "background-modifier-selected";
const LINE: &str = "border-subtle";

const PLAY_ICON: &str =
   r#"<svg viewBox="0 0 24 24"><path fill="currentColor" d="M6 4v16l14-8z"/></svg>"#;
const STOP_ICON: &str =
   r#"<svg viewBox="0 0 24 24"><path fill="currentColor" d="M5 5h14v14H5z"/></svg>"#;
const SAVE_ICON: &str = r#"<svg viewBox="0 0 24 24"><path fill="currentColor" d="M11 3h2v10l3.5-3.5 1.4 1.4L12 16.8l-5.9-5.9 1.4-1.4L11 13zM5 19h14v2H5z"/></svg>"#;

type Drawn<T = ()> = Result<T, UiError>;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Step {
   #[default]
   Pick,
   Destination,
   Progress,
}

/// What a window opens on.
#[derive(Clone, Copy, Default)]
pub struct Init {
   /// The server shown first.
   pub focus:    Option<u64>,
   /// The server whose sounds are all ticked.
   pub all_from: Option<u64>,
   pub step:     Step,
}

/// The ticked sounds, in the order they were ticked.
#[derive(Default)]
struct Selection {
   items: Vec<Item>,
   ids:   HashSet<u64>,
}

impl Selection {
   fn all_from(groups: &[Group], server: Option<u64>) -> Self {
      let mut selection = Self::default();
      if let Some(group) = groups.iter().find(|group| Some(group.id) == server) {
         selection.set(&group.sounds, true);
      }
      selection
   }

   fn set(&mut self, items: &[Item], on: bool) {
      if on {
         for item in items {
            if self.ids.insert(item.id) {
               self.items.push(item.clone());
            }
         }
      } else {
         for item in items {
            self.ids.remove(&item.id);
         }
         self.items.retain(|item| self.ids.contains(&item.id));
      }
   }

   fn holds(&self, item: &Item) -> bool {
      self.ids.contains(&item.id)
   }

   fn count_from(&self, server: u64) -> usize {
      self
         .items
         .iter()
         .filter(|item| item.source == server)
         .count()
   }
}

struct Tile {
   frame:    Node,
   play:     Node,
   play_box: Node,
   save:     Node,
   check:    Node,
   ticked:   bool,
}

struct RailRow {
   frame: Node,
   badge: Option<Node>,
   count: usize,
}

struct Picker {
   /// The server whose sounds show without a search.
   focused: Option<u64>,
   query:   String,
   search:  Node,
   rail:    Vec<RailRow>,
   select:  Node,
   clear:   Node,
   save:    Node,
   heading: Node,
   volume:  Option<Node>,
   icon:    Node,
   percent: Node,
   scroll:  Node,
   grid:    Node,
   /// Every sound the search matches, or the server's.
   shown:   Vec<Item>,
   /// The first of them, as many as are drawn so far.
   tiles:   Vec<Tile>,
}

struct Chooser {
   candidates: Vec<(Guild, u32)>,
   filter:     String,
   list:       Node,
   body:       Node,
   create:     Node,
   /// The new server's name, while one is made.
   naming:     Option<Node>,
   /// The rows drawn, by their place in `candidates`.
   rows:       Vec<(usize, Node)>,
   /// What stands in for the rows when there are none.
   empty:      Option<Node>,
   options:    Node,
   extra_name: Option<Node>,
   short_name: Option<Node>,
   plan:       Node,
   plan_body:  Node,
}

struct Running {
   title:   Node,
   bar:     Option<Node>,
   copied:  Node,
   skipped: Node,
   failed:  Node,
   left:    Node,
   chips:   Node,
   reached: usize,
   log:     Node,
   /// The rows of the log, the newest first.
   lines:   VecDeque<Node>,
   said:    String,
}

enum View {
   Empty,
   Pick(Picker),
   Destination(Chooser),
   Progress(Running),
}

struct Window {
   tag:       u32,
   _mounted:  Mounted,
   root:      Node,
   subtitle:  Node,
   body:      Node,
   footer:    Node,
   buttons:   Vec<Node>,
   step:      Step,
   /// When the footer's buttons last became others.
   changed:   u64,
   init:      Init,
   /// It opened on a running clone, so what `init` asked for comes after.
   deferred:  bool,
   groups:    Vec<Group>,
   selection: Selection,
   target:    Option<Target>,
   options:   CloneOptions,
   view:      View,
}

thread_local! {
   static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
   static OPENED: Cell<u32> = const { Cell::new(0) };
   /// Set while [`draw_rest`] runs.
   static DRAWING: Cell<bool> = const { Cell::new(false) };
}

// Building blocks

/// A column as wide as its parent.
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

/// A box that keeps `width` in a row whose other parts want more room.
fn fixed(width: u32) -> BoxStyle {
   BoxStyle {
      fill: false,
      width: Some(width),
      min_width: Some(width),
      ..plain_box()
   }
}

fn centered(style: BoxStyle) -> BoxStyle {
   BoxStyle {
      align: Align::Center,
      justify: Justify::Center,
      ..style
   }
}

fn color(name: &str) -> Option<String> {
   Some(name.to_owned())
}

fn lit(background: &str) -> Option<BoxHover> {
   Some(BoxHover {
      background: color(background),
      border:     None,
      opacity:    1.0,
   })
}

fn container(style: &BoxStyle) -> Drawn<Node> {
   Node::create_box(TAG_INERT, style)
}

fn column(gap: u32) -> Drawn<Node> {
   container(&BoxStyle { gap, ..plain_box() })
}

fn row(gap: u32) -> Drawn<Node> {
   container(&BoxStyle {
      row: true,
      gap,
      align: Align::Center,
      ..plain_box()
   })
}

fn words(value: &str, size: u32, weight: u32, tint: &str) -> Label {
   Label {
      text: value.to_owned(),
      size,
      weight,
      color: color(tint),
      opacity: 1.0,
      clip: false,
   }
}

fn text(value: &str, size: u32, weight: u32, tint: &str) -> Drawn<Node> {
   Node::create_label(TAG_INERT, &words(value, size, weight, tint))
}

/// One line, cut off where its room ends.
fn line(value: &str, size: u32, weight: u32, tint: &str) -> Drawn<Node> {
   Node::create_label(TAG_INERT, &Label {
      clip: true,
      ..words(value, size, weight, tint)
   })
}

fn put(parent: &Node, child: &Node) {
   parent.insert(child, None);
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

/// A picture to press, with `tip` as its tooltip.
fn picture(svg: &str, tip: &str, disabled: bool) -> Component {
   Component::Button(Button {
      label: tip.to_owned(),
      icon: Some(Icon::Svg(svg.to_owned())),
      style: ButtonStyle::Icon,
      active: false,
      disabled,
   })
}

fn field(tag: u32, initial: &str, placeholder: &str, focuses: bool) -> Drawn<Node> {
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
   Ok(field)
}

fn scroll(height: u32) -> Drawn<Node> {
   Node::create(
      TAG_INERT,
      &Component::Scroll(Scroll {
         max_height: Some(height),
         columns:    1,
      }),
   )
}

fn note(value: &str) -> Drawn<Node> {
   let holder = container(&BoxStyle {
      padding: (24, 24),
      align: Align::Center,
      ..plain_box()
   })?;
   put(&holder, &text(value, 14, 400, MUTED)?);
   Ok(holder)
}

fn card(title: Option<&str>) -> Drawn<Node> {
   let card = container(&BoxStyle {
      gap: 4,
      padding: (12, 10),
      background: color(SURFACE),
      border: color(LINE),
      border_width: 1,
      radius: 8,
      ..plain_box()
   })?;
   if let Some(title) = title {
      put(&card, &text(&title.to_uppercase(), 12, 600, MUTED)?);
   }
   Ok(card)
}

/// `name` the way Discord shortens it for a server without a picture.
fn acronym(name: &str) -> String {
   let mut short = String::new();
   let mut inside = false;
   for ch in name.replace("'s ", " ").chars() {
      let word = ch.is_ascii_alphanumeric() || ch == '_';
      if !(word && inside || ch.is_whitespace()) {
         short.push(ch);
      }
      inside = word;
   }
   short
}

/// A square with `mark` in it, in place of a server's picture.
fn lettered(mark: &str, size: u32, letters: u32) -> Drawn<Node> {
   let square = container(&centered(BoxStyle {
      height: Some(size),
      background: color(ACTIVE),
      radius: size * 3 / 10,
      ..fixed(size)
   }))?;
   put(&square, &text(mark, letters, 600, TEXT)?);
   Ok(square)
}

fn server_icon(id: u64, name: &str, icon: Option<&str>, size: u32) -> Drawn<Node> {
   let letters = (size / 3).max(8);
   if id == DEFAULTS_SOURCE {
      return lettered("🔊", size, letters);
   }
   let drawn = Node::create_server_icon(TAG_INERT, id, size).or_else(|err| {
      let icon = icon.ok_or(err)?;
      let pixels = if size <= 32 { 64 } else { 128 };
      Node::create(
         TAG_INERT,
         &Component::Image(Image {
            url:    format!("https://cdn.discordapp.com/icons/{id}/{icon}.webp?size={pixels}"),
            width:  size,
            height: size,
         }),
      )
   });
   let Ok(drawn) = drawn else {
      return lettered(&acronym(name), size, letters);
   };
   let holder = container(&centered(BoxStyle {
      height: Some(size),
      ..fixed(size)
   }))?;
   put(&holder, &drawn);
   Ok(holder)
}

fn offset(base: u32, at: usize) -> u32 {
   base.saturating_add(u32::try_from(at).unwrap_or(u32::MAX))
}

fn drawn(what: &str, result: Drawn) {
   if let Err(err) = result {
      write(Level::Warn, &format!("{what}: {}", err.name()));
   }
}

/// Runs `change` on the open window, if there is one.
fn with_window(what: &str, change: impl FnOnce(&mut Window) -> Drawn) {
   WINDOW.with_borrow_mut(|window| {
      if let Some(window) = window {
         drawn(what, change(window));
      }
   });
}

// Picking sounds

fn tile_style(ticked: bool) -> BoxStyle {
   BoxStyle {
      row: true,
      gap: 8,
      align: Align::Center,
      padding: (8, 8),
      background: color(HOVER),
      border: ticked.then(|| BRAND.to_owned()),
      border_width: 2,
      radius: 8,
      hover: Some(BoxHover {
         background: color(ACTIVE),
         border:     ticked.then(|| BRAND.to_owned()),
         opacity:    1.0,
      }),
      pressable: true,
      ..plain_box()
   }
}

fn round(on: bool) -> BoxStyle {
   centered(BoxStyle {
      height: Some(28),
      background: color(if on { BRAND } else { RAIL }),
      radius: 14,
      hover: lit(BRAND),
      // The host's small icon button is 32 wide.
      ..fixed(32)
   })
}

fn play_look(on: bool) -> Component {
   if on {
      picture(STOP_ICON, "Stop", false)
   } else {
      picture(PLAY_ICON, "Play", false)
   }
}

fn emoji(item: &Item) -> Drawn<Node> {
   let holder = container(&centered(BoxStyle {
      height: Some(24),
      ..fixed(24)
   }))?;
   let own = match (item.emoji_id, &item.emoji_name) {
      (Some(id), _) => {
         Node::create(
            TAG_INERT,
            &Component::Image(Image {
               url:    emoji_url(id),
               width:  24,
               height: 24,
            }),
         )
         .ok()
      },
      (None, Some(name)) => Some(text(name, 20, 400, TEXT)?),
      (None, None) => None,
   };
   let own = match own {
      Some(own) => own,
      None => {
         Node::create_label(TAG_INERT, &Label {
            opacity: 0.5,
            ..words("🔊", 20, 400, TEXT)
         })?
      },
   };
   put(&holder, &own);
   Ok(holder)
}

fn tile(at: usize, item: &Item, source: Option<&str>, ticked: bool) -> Drawn<Tile> {
   let frame = Node::create_box(offset(TAG_TILES, at), &tile_style(ticked))?;
   put(&frame, &emoji(item)?);
   let names = column(0)?;
   put(&names, &line(&item.name, 14, 500, TEXT)?);
   if let Some(source) = source {
      put(&names, &line(source, 12, 400, MUTED)?);
   }
   put(&frame, &names);
   let playing = previewed() == Some(item.id);
   let play_box = container(&round(playing))?;
   let play = Node::create(offset(TAG_PLAYS, at), &play_look(playing))?;
   put(&play_box, &play);
   put(&frame, &play_box);
   let save_box = container(&round(false))?;
   let save = Node::create(offset(TAG_SAVES, at), &save_look())?;
   put(&save_box, &save);
   put(&frame, &save_box);
   let check = container(&centered(BoxStyle {
      height: Some(18),
      background: color(BRAND),
      radius: 9,
      ..fixed(18)
   }))?;
   put(&check, &text("✓", 11, 700, WHITE)?);
   if ticked {
      put(&frame, &check);
   }
   Ok(Tile {
      frame,
      play,
      play_box,
      save,
      check,
      ticked,
   })
}

fn save_look() -> Component {
   picture(SAVE_ICON, "Save to your PC", SAVING.get())
}

impl Tile {
   fn tick(&mut self, on: bool) -> Drawn {
      if self.ticked == on {
         return Ok(());
      }
      self.ticked = on;
      if on {
         put(&self.frame, &self.check);
      } else {
         self.frame.remove(&self.check);
      }
      self.frame.update_box(&tile_style(on))
   }
}

fn rail_style(active: bool) -> BoxStyle {
   BoxStyle {
      row: true,
      gap: 8,
      align: Align::Center,
      padding: (6, 6),
      background: active.then(|| ACTIVE.to_owned()),
      radius: 6,
      hover: lit(if active { ACTIVE } else { HOVER }),
      pressable: true,
      ..plain_box()
   }
}

impl RailRow {
   fn new(at: usize, group: &Group) -> Drawn<Self> {
      let frame = Node::create_box(offset(TAG_GROUPS, at), &rail_style(false))?;
      put(
         &frame,
         &server_icon(group.id, &group.name, group.icon.as_deref(), 32)?,
      );
      let names = column(0)?;
      put(&names, &line(&group.name, 14, 500, TEXT)?);
      put(
         &names,
         &line(&plural(group.sounds.len(), "sound"), 12, 400, MUTED)?,
      );
      put(&frame, &names);
      Ok(Self {
         frame,
         badge: None,
         count: 0,
      })
   }

   fn show_count(&mut self, count: usize) -> Drawn {
      if self.count == count {
         return Ok(());
      }
      self.count = count;
      if let Some(badge) = self.badge.take() {
         self.frame.remove(&badge);
      }
      if count == 0 {
         return Ok(());
      }
      let badge = container(&centered(BoxStyle {
         fill: false,
         min_width: Some(18),
         height: Some(18),
         padding: (5, 0),
         background: color(BRAND),
         radius: 9,
         ..plain_box()
      }))?;
      put(&badge, &text(&count.to_string(), 11, 700, WHITE)?);
      put(&self.frame, &badge);
      self.badge = Some(badge);
      Ok(())
   }
}

fn volume_icon(volume: f64) -> &'static str {
   match volume.round() {
      volume if volume <= 0.0 => "🔇",
      volume if volume < 50.0 => "🔉",
      _ => "🔊",
   }
}

#[expect(clippy::cast_possible_truncation, reason = "the volume is 0 to 100")]
fn volume_slider(volume: f64) -> Slider {
   Slider {
      min:   0.0,
      max:   100.0,
      step:  1.0,
      value: volume as f32,
      // A labeled mark keeps the host from making room for a bubble above.
      marks: vec![SliderMark {
         value: 0.0,
         label: Some(String::new()),
      }],
   }
}

impl Picker {
   fn new(groups: &[Group], selection: &Selection, focus: Option<u64>) -> Drawn<(Node, Self)> {
      let body = container(&BoxStyle {
         row: true,
         background: color(SURFACE),
         border: color(LINE),
         border_width: 1,
         radius: 8,
         ..plain_box()
      })?;
      put(&body, &strut(STEP_LEAST)?);
      let side = container(&BoxStyle {
         background: color(RAIL),
         radius: 8,
         ..fixed(240)
      })?;
      let rail_scroll = scroll(STEP_HEIGHT - 2)?;
      let list = container(&BoxStyle {
         padding: (6, 6),
         ..plain_box()
      })?;
      let mut rail = Vec::with_capacity(groups.len());
      for (at, group) in groups.iter().enumerate() {
         let row = RailRow::new(at, group)?;
         put(&list, &row.frame);
         rail.push(row);
      }
      put(&rail_scroll, &list);
      put(&side, &rail_scroll);
      put(&body, &side);
      put(
         &body,
         &container(&BoxStyle {
            background: color(LINE),
            ..fixed(1)
         })?,
      );

      let main = column(0)?;
      let toolbar = container(&BoxStyle {
         row: true,
         gap: 8,
         align: Align::Center,
         padding: (12, 0),
         margin: (10, 6),
         ..plain_box()
      })?;
      let search_box = column(0)?;
      let search = field(TAG_SEARCH, "", "Search sounds in every server", true)?;
      put(&search_box, &search);
      put(&toolbar, &search_box);
      let tool = |tag| Node::create(tag, &control("", ButtonStyle::Secondary, true));
      let (select, clear, save) = (tool(TAG_SELECT)?, tool(TAG_CLEAR)?, tool(TAG_SAVE)?);
      for button in [&select, &clear, &save] {
         put(&toolbar, button);
      }
      put(&main, &toolbar);

      let headings = container(&BoxStyle {
         row: true,
         gap: 12,
         align: Align::Center,
         padding: (12, 0),
         margin: (2, 6),
         ..plain_box()
      })?;
      let heading_box = column(0)?;
      let heading = line("", 12, 600, MUTED)?;
      put(&heading_box, &heading);
      put(&headings, &heading_box);
      let level = preview_volume();
      let icon_box = container(&centered(fixed(18)))?;
      let icon = text(volume_icon(level), 14, 400, MUTED)?;
      put(&icon_box, &icon);
      let track = container(&fixed(120))?;
      let volume = Node::create_slider(TAG_VOLUME, &volume_slider(level)).ok();
      if let Some(volume) = &volume {
         put(&track, volume);
      }
      let percent_box = container(&BoxStyle {
         align: Align::End,
         ..fixed(34)
      })?;
      let percent = text(&format!("{}%", level.round()), 12, 400, MUTED)?;
      put(&percent_box, &percent);
      let control = container(&BoxStyle {
         row: true,
         gap: 6,
         align: Align::Center,
         ..fixed(184)
      })?;
      for part in [&icon_box, &track, &percent_box] {
         put(&control, part);
      }
      put(&headings, &control);
      put(&main, &headings);

      let tiles = scroll(STEP_HEIGHT - 86)?;
      let grid = column(0)?;
      put(&tiles, &grid);
      put(&main, &tiles);
      put(&body, &main);
      let mut picker = Self {
         focused: focus
            .filter(|focus| groups.iter().any(|group| group.id == *focus))
            .or_else(|| groups.first().map(|group| group.id)),
         query: String::new(),
         search,
         rail,
         select,
         clear,
         save,
         heading,
         volume,
         icon,
         percent,
         scroll: tiles,
         grid,
         shown: Vec::new(),
         tiles: Vec::new(),
      };
      picker.show(groups, selection)?;
      Ok((body, picker))
   }

   /// Draws the sounds the search or the picked server comes to.
   fn show(&mut self, groups: &[Group], selection: &Selection) -> Drawn {
      let query = self.query.trim().to_lowercase();
      let found = if query.is_empty() {
         groups
            .iter()
            .filter(|group| Some(group.id) == self.focused)
            .flat_map(|group| &group.sounds)
            .collect::<Vec<_>>()
      } else {
         groups
            .iter()
            .flat_map(|group| {
               group
                  .sounds
                  .iter()
                  .filter(|item| item.name.to_lowercase().contains(&query))
            })
            .collect()
      };
      let heading = if query.is_empty() {
         groups
            .iter()
            .find(|group| Some(group.id) == self.focused)
            .map(|group| format!("{}: {}", group.name, plural(group.sounds.len(), "sound")))
            .unwrap_or_default()
      } else {
         // As the original counts them, `2 matchs` and all.
         format!(
            "{} for \"{}\"",
            plural(found.len(), "match"),
            self.query.trim()
         )
      };
      self.heading.update_label(&Label {
         clip: true,
         ..words(&heading.to_uppercase(), 12, 600, MUTED)
      })?;
      for (row, group) in self.rail.iter().zip(groups) {
         let active = query.is_empty() && Some(group.id) == self.focused;
         row.frame.update_box(&rail_style(active))?;
      }

      let grid = container(&BoxStyle {
         gap: 8,
         padding: (12, 0),
         margin: (0, 12),
         ..plain_box()
      })?;
      if found.is_empty() {
         put(&grid, &note("No sounds match that search.")?);
      }
      self.shown = found.into_iter().cloned().collect();
      self.tiles.clear();
      self.scroll.remove(&self.grid);
      self.grid = grid;
      self.draw_more(groups, selection)?;
      put(&self.scroll, &self.grid);
      self.show_ticks(groups, selection)
   }

   /// Draws the next [`TILES_AT_ONCE`] of the sounds shown.
   fn draw_more(&mut self, groups: &[Group], selection: &Selection) -> Drawn {
      let searched = !self.query.trim().is_empty();
      let from = self.tiles.len();
      let to = self.shown.len().min(from + TILES_AT_ONCE);
      for chunk in self.shown[from..to].chunks(COLUMNS) {
         let cells = row(8)?;
         for item in chunk {
            let source = groups
               .iter()
               .find(|group| searched && group.id == item.source)
               .map(|group| group.name.as_str());
            let tile = tile(self.tiles.len(), item, source, selection.holds(item))?;
            put(&cells, &tile.frame);
            self.tiles.push(tile);
         }
         for _ in chunk.len()..COLUMNS {
            put(&cells, &column(0)?);
         }
         put(&self.grid, &cells);
      }
      Ok(())
   }

   fn all_ticked(&self, selection: &Selection) -> bool {
      !self.shown.is_empty() && self.shown.iter().all(|item| selection.holds(item))
   }

   /// Brings the ticks, counts and buttons in line with `selection`.
   fn show_ticks(&mut self, groups: &[Group], selection: &Selection) -> Drawn {
      for (tile, item) in self.tiles.iter_mut().zip(&self.shown) {
         tile.tick(selection.holds(item))?;
      }
      for (row, group) in self.rail.iter_mut().zip(groups) {
         row.show_count(selection.count_from(group.id))?;
      }
      let label = if self.all_ticked(selection) {
         "Clear These"
      } else {
         "Select These"
      };
      self.select.update(&control(
         label,
         ButtonStyle::Secondary,
         self.shown.is_empty(),
      ))?;
      self.clear.update(&control(
         "Clear All",
         ButtonStyle::Secondary,
         selection.items.is_empty(),
      ))?;
      self.show_save(selection)
   }

   fn show_save(&self, selection: &Selection) -> Drawn {
      let count = selection.items.len();
      let saving = SAVING.get();
      let label = if saving {
         "Saving…".to_owned()
      } else {
         format!("Save Selected ({count})")
      };
      self.save.update(&control(
         &label,
         ButtonStyle::Secondary,
         saving || count == 0,
      ))
   }
}

// Choosing where they go

fn valid_name(name: &str) -> bool {
   sanitize_server_name(name).chars().count() >= 2
}

fn server_style(active: bool) -> BoxStyle {
   BoxStyle {
      gap: 10,
      padding: (8, 8),
      ..rail_style(active)
   }
}

fn server_row(at: usize, guild: &Guild, used: u32, needed: usize, active: bool) -> Drawn<Node> {
   let frame = Node::create_box(offset(TAG_SERVERS, at), &server_style(active))?;
   put(
      &frame,
      &server_icon(guild.id, &guild.name, guild.icon.as_deref(), 40)?,
   );
   let names = column(3)?;
   put(&names, &line(&guild.name, 14, 500, TEXT)?);
   let fits = guild.slots().saturating_sub(used) as usize >= needed;
   let holder = row(0)?;
   let pill = container(&BoxStyle {
      fill: false,
      padding: (8, 1),
      background: color(RAIL),
      radius: 10,
      ..plain_box()
   })?;
   put(
      &pill,
      &text(
         &format!("Sounds {used}/{}", guild.slots()),
         12,
         400,
         if fits { GREEN } else { YELLOW },
      )?,
   );
   put(&holder, &pill);
   put(&names, &holder);
   put(&frame, &names);
   Ok(frame)
}

fn option_row(tag: u32, title: &str, note: &str, on: bool) -> Drawn<Node> {
   let holder = container(&BoxStyle {
      row: true,
      gap: 12,
      align: Align::Center,
      padding: (0, 6),
      ..plain_box()
   })?;
   let names = column(0)?;
   put(&names, &text(title, 14, 500, TEXT)?);
   put(&names, &text(note, 12, 400, MUTED)?);
   put(&holder, &names);
   put(
      &holder,
      &Node::create(
         tag,
         &Component::Toggle(Toggle {
            label: String::new(),
            on,
         }),
      )?,
   );
   Ok(holder)
}

impl Chooser {
   fn new(needed: usize, target: Option<&Target>, options: &CloneOptions) -> Drawn<(Node, Self)> {
      let halves = container(&BoxStyle {
         row: true,
         gap: 12,
         ..plain_box()
      })?;
      let body = propped(&halves, STEP_LEAST)?;
      let left = column(8)?;
      put(&left, &field(TAG_FILTER, "", "Search your servers", false)?);
      let frame = container(&BoxStyle {
         background: color(SURFACE),
         border: color(LINE),
         border_width: 1,
         radius: 8,
         ..plain_box()
      })?;
      let list = scroll(STEP_HEIGHT - 48)?;
      put(&frame, &list);
      put(&left, &frame);
      put(&halves, &left);

      let right = container(&fixed(320))?;
      let side_scroll = scroll(STEP_HEIGHT)?;
      let side = column(10)?;
      let chosen = card(Some("Selected"))?;
      put(&chosen, &text(&plural(needed, "sound"), 14, 400, TEXT)?);
      put(&side, &chosen);
      let switches = card(None)?;
      put(
         &switches,
         &option_row(
            TAG_SKIP,
            "Skip duplicates",
            "Don't copy a sound whose name is already in the server.",
            options.skip,
         )?,
      );
      put(
         &switches,
         &option_row(
            TAG_EMOJIS,
            "Keep emojis",
            "Copy each sound's emoji too, when Discord accepts it.",
            options.emojis,
         )?,
      );
      put(
         &switches,
         &option_row(
            TAG_OVERFLOW,
            "New servers when full",
            &format!(
               "Make up to {} extra servers once this one runs out of slots.",
               options.max_overflow
            ),
            options.overflow,
         )?,
      );
      put(&side, &switches);
      let plan = card(Some("Plan"))?;
      let plan_body = column(6)?;
      put(&plan, &plan_body);
      put(&side, &plan);
      put(
         &side,
         &text(
            "Discord rate-limits sound uploads, so big clones can take a while. Cloning keeps \
             going if you close this window.",
            12,
            400,
            MUTED,
         )?,
      );
      if job_running() {
         put(
            &side,
            &text(
               "Another sound clone is still running. Wait for it or cancel it first.",
               14,
               400,
               YELLOW,
            )?,
         );
      }
      put(&side_scroll, &side);
      put(&right, &side_scroll);
      put(&halves, &right);

      let servers = column(0)?;
      put(&list, &servers);
      let create = Node::create_box(TAG_CREATE, &server_style(false))?;
      let mut chooser = Self {
         candidates: library::candidates(),
         filter: String::new(),
         list,
         body: servers,
         create,
         naming: None,
         rows: Vec::new(),
         empty: None,
         options: switches,
         extra_name: None,
         short_name: None,
         plan,
         plan_body,
      };
      chooser.show_servers(needed, target)?;
      chooser.show_extra_name(options)?;
      chooser.show_plan(needed, target, options)?;
      Ok((body, chooser))
   }

   /// Draws the servers the filter leaves.
   fn show_servers(&mut self, needed: usize, target: Option<&Target>) -> Drawn {
      let body = container(&BoxStyle {
         padding: (6, 6),
         ..plain_box()
      })?;
      let creating = matches!(target, Some(Target::Create(_)));
      let create = Node::create_box(TAG_CREATE, &server_style(creating))?;
      put(&create, &lettered("+", 40, 22)?);
      let names = column(3)?;
      put(&names, &line("Create a new server", 14, 500, TEXT)?);
      put(
         &names,
         &line(
            &format!("A fresh server has {NEW_GUILD_SOUND_SLOTS} sound slots"),
            12,
            400,
            MUTED,
         )?,
      );
      put(&create, &names);
      put(&body, &create);
      self.create = create;
      self.naming = None;
      if let Some(Target::Create(name)) = target {
         let naming = naming(name, false)?;
         put(&body, &naming);
         self.naming = Some(naming);
      }

      let filter = self.filter.trim().to_lowercase();
      self.rows.clear();
      for (at, (guild, used)) in self.candidates.iter().enumerate() {
         if !guild.name.to_lowercase().contains(&filter) {
            continue;
         }
         let active = target == Some(&Target::Existing(guild.id));
         let row = server_row(at, guild, *used, needed, active)?;
         put(&body, &row);
         self.rows.push((at, row));
      }
      self.empty = None;
      if self.rows.is_empty() {
         let empty = note(if self.filter.is_empty() {
            "You can't add sounds to any of your servers. Create a new one instead"
         } else {
            "No matching servers you can add sounds to"
         })?;
         put(&body, &empty);
         self.empty = Some(empty);
      }
      self.list.remove(&self.body);
      put(&self.list, &body);
      self.body = body;
      Ok(())
   }

   /// Brings the servers' slots in line with what has loaded since, their rows
   /// staying where they are.
   fn show_room(&mut self, needed: usize, target: Option<&Target>) -> Drawn {
      let before = std::mem::replace(&mut self.candidates, library::candidates());
      let same = before.len() == self.candidates.len()
         && before
            .iter()
            .zip(&self.candidates)
            .all(|((old, _), (new, _))| old.id == new.id);
      if !same {
         return self.show_servers(needed, target);
      }
      for (at, shown) in &mut self.rows {
         let (Some((old, was)), Some((guild, used))) = (before.get(*at), self.candidates.get(*at))
         else {
            continue;
         };
         if was == used && old.slots() == guild.slots() {
            continue;
         }
         let active = target == Some(&Target::Existing(guild.id));
         let row = server_row(*at, guild, *used, needed, active)?;
         self.body.insert(&row, Some(shown));
         self.body.remove(shown);
         *shown = row;
      }
      Ok(())
   }

   /// Moves the mark to `target`.
   fn show_target(&mut self, target: Option<&Target>) -> Drawn {
      let creating = matches!(target, Some(Target::Create(_)));
      self.create.update_box(&server_style(creating))?;
      for (at, row) in &self.rows {
         let active = self
            .candidates
            .get(*at)
            .is_some_and(|(guild, _)| target == Some(&Target::Existing(guild.id)));
         row.update_box(&server_style(active))?;
      }
      match (target, self.naming.take()) {
         (Some(Target::Create(name)), None) => {
            let naming = naming(name, true)?;
            let next = self.rows.first().map(|(_, row)| row);
            self.body.insert(&naming, next.or(self.empty.as_ref()));
            self.naming = Some(naming);
         },
         (Some(Target::Create(_)), naming) => self.naming = naming,
         (_, Some(naming)) => self.body.remove(&naming),
         _ => {},
      }
      Ok(())
   }

   /// The name of extra servers, shown while they may be made.
   fn show_extra_name(&mut self, options: &CloneOptions) -> Drawn {
      if !options.overflow {
         if let Some(field) = self.extra_name.take() {
            self.options.remove(&field);
         }
         self.short_name = None;
         return Ok(());
      }
      if self.extra_name.is_none() {
         let holder = container(&BoxStyle {
            gap: 4,
            margin: (4, 0),
            ..plain_box()
         })?;
         put(&holder, &text("Name for extra servers", 12, 400, MUTED)?);
         put(
            &holder,
            &field(TAG_OVERFLOW_NAME, &options.overflow_name, "", false)?,
         );
         put(&self.options, &holder);
         self.extra_name = Some(holder);
      }
      let short = !valid_name(&options.overflow_name);
      if let Some(holder) = &self.extra_name
         && short != self.short_name.is_some()
      {
         if let Some(warning) = self.short_name.take() {
            holder.remove(&warning);
         } else {
            let warning = text("Server names need at least 2 characters.", 14, 400, YELLOW)?;
            put(holder, &warning);
            self.short_name = Some(warning);
         }
      }
      Ok(())
   }

   fn show_plan(
      &mut self,
      needed: usize,
      target: Option<&Target>,
      options: &CloneOptions,
   ) -> Drawn {
      let body = column(6)?;
      for (words, tint, size) in self.plan(needed, target, options) {
         put(&body, &text(&words, size, 400, tint)?);
      }
      self.plan.remove(&self.plan_body);
      put(&self.plan, &body);
      self.plan_body = body;
      Ok(())
   }

   /// The plan's lines, each with its color and size.
   fn plan(
      &self,
      needed: usize,
      target: Option<&Target>,
      options: &CloneOptions,
   ) -> Vec<(String, &'static str, u32)> {
      let each = NEW_GUILD_SOUND_SLOTS as usize;
      let room = match target {
         Some(Target::Create(_)) => Some(("The new server".to_owned(), each)),
         Some(Target::Existing(id)) => {
            self
               .candidates
               .iter()
               .find(|(guild, _)| guild.id == *id)
               .map(|(guild, used)| {
                  (
                     guild.name.clone(),
                     guild.slots().saturating_sub(*used) as usize,
                  )
               })
         },
         None => None,
      };
      let Some((name, free)) = room else {
         return vec![("Pick where the sounds go.".to_owned(), TEXT, 14)];
      };
      let most = options.max_overflow as usize;
      let short = needed.saturating_sub(free);
      let wanted = short.div_ceil(each);
      let extra = if options.overflow {
         wanted.min(most)
      } else {
         0
      };
      let lost = short.saturating_sub(extra * each);
      let mut lines = vec![(
         format!("{name} has room for {}.", plural(free, "sound")),
         TEXT,
         14,
      )];
      if extra > 0 {
         lines.push((
            format!(
               "Will create {} for the rest.",
               plural(extra, "extra server")
            ),
            TEXT,
            14,
         ));
      }
      if lost > 0 {
         let why = if !options.overflow {
            ". Turn on \"New servers when full\" to fit everything".to_owned()
         } else if wanted > most {
            format!(" (it would need {wanted} extra servers, the limit is {most})")
         } else {
            String::new()
         };
         lines.push((
            format!(
               "{} won't fit and will be skipped{why}.",
               plural(lost, "sound")
            ),
            YELLOW,
            14,
         ));
      }
      if options.skip {
         lines.push((
            "Duplicates are skipped, so fewer may get copied.".to_owned(),
            MUTED,
            12,
         ));
      }
      lines
   }
}

fn naming(name: &str, focuses: bool) -> Drawn<Node> {
   let holder = container(&BoxStyle {
      row: true,
      margin: (4, 10),
      ..plain_box()
   })?;
   put(&holder, &container(&fixed(58))?);
   let inside = column(0)?;
   put(
      &inside,
      &field(TAG_SERVER_NAME, name, "Server name", focuses)?,
   );
   put(&holder, &inside);
   put(&holder, &container(&fixed(8))?);
   Ok(holder)
}

// The clone at work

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

fn headline(job: &Job) -> String {
   match &job.status {
      Status::Running => {
         job.waiting_until.map_or_else(
            || format!("Copying… {} / {}", job.processed, job.total),
            |until| {
               format!(
                  "Rate limited by Discord. Going again in {}",
                  duration(until.saturating_sub(now()))
               )
            },
         )
      },
      Status::Done => {
         let finished = job.finished.unwrap_or_else(now);
         format!(
            "Finished in {}",
            duration(finished.saturating_sub(job.started))
         )
      },
      Status::Cancelled => "Cancelled".to_owned(),
      Status::Failed(why) => format!("Stopped: {why}"),
   }
}

fn log_line(entry: &LogEntry) -> Drawn<Node> {
   let (label, tint) = match entry.outcome {
      Outcome::Success => ("Copied", GREEN),
      Outcome::Skipped => ("Skipped", YELLOW),
      Outcome::Failed => ("Failed", RED),
      Outcome::Info => ("Info", MUTED),
   };
   let cells = container(&BoxStyle {
      row: true,
      gap: 10,
      padding: (12, 3),
      ..plain_box()
   })?;
   let status = container(&fixed(64))?;
   put(&status, &text(label, 13, 600, tint)?);
   put(&cells, &status);
   let name = container(&fixed(200))?;
   put(
      &name,
      &line(entry.name.as_deref().unwrap_or_default(), 13, 400, TEXT)?,
   );
   put(&cells, &name);
   let message = column(0)?;
   put(&message, &line(&entry.message, 13, 400, MUTED)?);
   put(&cells, &message);
   Ok(cells)
}

/// Nothing to see, holding the row it is in at least `least` tall.
fn strut(least: u32) -> Drawn<Node> {
   container(&BoxStyle {
      height: Some(least),
      ..fixed(0)
   })
}

/// `inside`, in a box at least `least` tall.
fn propped(inside: &Node, least: u32) -> Drawn<Node> {
   let holder = container(&BoxStyle {
      row: true,
      ..plain_box()
   })?;
   put(&holder, &strut(least)?);
   put(&holder, inside);
   Ok(holder)
}

impl Running {
   fn new(job: &Job) -> Drawn<(Node, Self)> {
      let inside = column(10)?;
      let body = propped(&inside, PROGRESS_HEIGHT)?;
      let title = text("", 16, 600, TEXT)?;
      put(&inside, &title);
      let bar = Node::create_progress(TAG_INERT, &Progress {
         value: 0.0,
         label: String::new(),
      })
      .ok();
      if let Some(bar) = &bar {
         put(&inside, bar);
      }
      let stats = container(&BoxStyle {
         row: true,
         gap: 14,
         wrap: true,
         ..plain_box()
      })?;
      let stat = |tint| -> Drawn<Node> {
         let stat = text("", 13, 400, tint)?;
         put(&stats, &stat);
         Ok(stat)
      };
      let (copied, skipped, failed, left) = (stat(GREEN)?, stat(YELLOW)?, stat(RED)?, stat(MUTED)?);
      put(&inside, &stats);
      let chips = container(&BoxStyle {
         row: true,
         gap: 6,
         wrap: true,
         ..plain_box()
      })?;
      put(&inside, &chips);
      let frame = container(&BoxStyle {
         padding: (0, 4),
         background: color(SURFACE),
         border: color(LINE),
         border_width: 1,
         radius: 8,
         ..plain_box()
      })?;
      let rows = scroll(LOG_HEIGHT)?;
      let log = column(0)?;
      put(&rows, &log);
      put(&frame, &propped(&rows, LOG_LEAST)?);
      put(&inside, &frame);
      let mut lines = VecDeque::new();
      for entry in job.log.iter().rev().take(SHOWN_LOG_LINES) {
         let row = log_line(entry)?;
         put(&log, &row);
         lines.push_back(row);
      }
      let mut running = Self {
         title,
         bar,
         copied,
         skipped,
         failed,
         left,
         chips,
         reached: 0,
         log,
         lines,
         said: String::new(),
      };
      running.show_reached(&job.destinations)?;
      running.show(job)?;
      Ok((body, running))
   }

   fn show_title(&mut self, job: &Job) -> Drawn {
      let said = headline(job);
      if self.said == said {
         return Ok(());
      }
      let tint = if matches!(job.status, Status::Failed(_)) {
         YELLOW
      } else {
         TEXT
      };
      self.title.update_label(&words(&said, 16, 600, tint))?;
      self.said = said;
      Ok(())
   }

   fn show(&mut self, job: &Job) -> Drawn {
      self.show_title(job)?;
      if let Some(bar) = &self.bar {
         #[expect(clippy::cast_precision_loss, reason = "counts stay far below 2^24")]
         let value = if job.total == 0 {
            1.0
         } else {
            job.processed as f32 / job.total as f32
         };
         bar.update_progress(&Progress {
            value,
            label: headline(job),
         })?;
      }
      let left = job.total.saturating_sub(job.processed);
      for (node, count, what, tint) in [
         (&self.copied, job.succeeded, "copied", GREEN),
         (&self.skipped, job.skipped, "skipped", YELLOW),
         (&self.failed, job.failed, "failed", RED),
         (&self.left, left, "left", MUTED),
      ] {
         node.update_label(&words(&format!("{count} {what}"), 13, 400, tint))?;
      }
      Ok(())
   }

   fn show_logged(&mut self, entry: &LogEntry) -> Drawn {
      let row = log_line(entry)?;
      self.log.insert(&row, self.lines.front());
      self.lines.push_front(row);
      if self.lines.len() > SHOWN_LOG_LINES
         && let Some(oldest) = self.lines.pop_back()
      {
         self.log.remove(&oldest);
      }
      Ok(())
   }

   /// Adds a chip for each server reached since the last look.
   fn show_reached(&mut self, reached: &[Reached]) -> Drawn {
      for (at, server) in reached.iter().enumerate().skip(self.reached) {
         let chip = Node::create_box(offset(TAG_REACHED, at), &BoxStyle {
            row: true,
            gap: 6,
            align: Align::Center,
            fill: false,
            padding: (7, 3),
            background: color(SURFACE),
            border: color(LINE),
            border_width: 1,
            radius: 14,
            hover: Some(BoxHover {
               background: color(HOVER),
               border:     color(LINE),
               opacity:    1.0,
            }),
            pressable: true,
            ..plain_box()
         })?;
         let icon = library::find(server.id).and_then(|guild| guild.icon);
         put(
            &chip,
            &server_icon(server.id, &server.name, icon.as_deref(), 20)?,
         );
         put(&chip, &text(&server.name, 14, 400, TEXT)?);
         if server.created {
            let tag = container(&BoxStyle {
               fill: false,
               padding: (5, 0),
               background: color(BRAND),
               radius: 4,
               ..plain_box()
            })?;
            put(&tag, &text("NEW", 10, 700, WHITE)?);
            put(&chip, &tag);
         }
         put(&self.chips, &chip);
      }
      self.reached = reached.len();
      Ok(())
   }
}

// The window around them

impl Window {
   /// Draws the step it is on, with the buttons that go with it.
   fn show(&mut self) -> Drawn {
      let (body, view) = match self.step {
         Step::Pick if self.groups.is_empty() => {
            let body = note(
               "None of your servers have soundboard sounds yet, and Discord's default sounds \
                didn't load.",
            )?;
            (body, View::Empty)
         },
         Step::Pick => {
            let focus = self.init.focus.or(self.init.all_from);
            let (body, picker) = Picker::new(&self.groups, &self.selection, focus)?;
            (body, View::Pick(picker))
         },
         Step::Destination => {
            let (body, chooser) = Chooser::new(
               self.selection.items.len(),
               self.target.as_ref(),
               &self.options,
            )?;
            (body, View::Destination(chooser))
         },
         Step::Progress => {
            JOB.with_borrow(|job| -> Drawn<_> {
               let Some(job) = job else {
                  return Ok((column(0)?, View::Empty));
               };
               let (body, running) = Running::new(job)?;
               Ok((body, View::Progress(running)))
            })?
         },
      };
      self.root.remove(&self.body);
      put(&self.root, &body);
      self.body = body;
      self.view = view;
      self.show_buttons()
   }

   /// The line under the title and the footer's buttons, which then hold still
   /// for [`GUARD`].
   fn show_buttons(&mut self) -> Drawn {
      let (subtitle, buttons) = match self.step {
         Step::Pick => {
            (
               "Pick the sounds you want to copy. Press ▶ to hear one, ⭳ to save one to your PC.",
               [
                  ("Cancel", ButtonStyle::Secondary),
                  ("", ButtonStyle::Primary),
               ],
            )
         },
         Step::Destination => {
            ("Choose where they go.", [
               ("Back", ButtonStyle::Secondary),
               ("Start Cloning", ButtonStyle::Primary),
            ])
         },
         Step::Progress => {
            let subtitle = JOB.with_borrow(|job| {
               match job.as_ref().map(|job| &job.status) {
                  Some(Status::Running) => {
                     "You can close this window. Copying keeps going in the background."
                  },
                  Some(Status::Cancelled) => "Cancelled.",
                  Some(Status::Failed(_)) => "Stopped early.",
                  Some(Status::Done) | None => "Done.",
               }
            });
            let buttons = if job_running() {
               [
                  ("Hide", ButtonStyle::Secondary),
                  ("Cancel Clone", ButtonStyle::Danger),
               ]
            } else {
               [
                  ("Clone More", ButtonStyle::Secondary),
                  ("Close", ButtonStyle::Primary),
               ]
            };
            (subtitle, buttons)
         },
      };
      self
         .subtitle
         .update_label(&words(subtitle, 14, 400, MUTED))?;
      for old in self.buttons.drain(..) {
         self.footer.remove(&old);
      }
      for (tag, (label, style)) in [TAG_LEFT, TAG_RIGHT].into_iter().zip(buttons) {
         let button = Node::create(
            tag,
            &Component::Button(Button {
               label: label.to_owned(),
               icon: None,
               style,
               // Makes the host fill a danger button.
               active: matches!(style, ButtonStyle::Danger),
               disabled: false,
            }),
         )?;
         put(&self.footer, &button);
         self.buttons.push(button);
      }
      self.changed = now();
      self.show_next()
   }

   /// Whether the clone can start as things are set.
   fn ready(&self) -> bool {
      let target = match &self.target {
         Some(Target::Existing(id)) => library::find(*id).is_some(),
         Some(Target::Create(name)) => valid_name(name),
         None => false,
      };
      target
         && (!self.options.overflow || valid_name(&self.options.overflow_name))
         && !self.selection.items.is_empty()
         && !job_running()
   }

   /// The button that goes on, as the step stands.
   fn show_next(&self) -> Drawn {
      let count = self.selection.items.len();
      let (label, disabled) = match self.step {
         Step::Pick => (format!("Next ({count})"), count == 0),
         Step::Destination => ("Start Cloning".to_owned(), !self.ready()),
         Step::Progress => return Ok(()),
      };
      match self.buttons.get(1) {
         Some(button) => button.update(&control(&label, ButtonStyle::Primary, disabled)),
         None => Ok(()),
      }
   }

   /// Ticks or unticks `items`.
   fn tick(&mut self, items: &[Item], on: bool) -> Drawn {
      self.selection.set(items, on);
      self.show_selection()
   }

   fn show_selection(&mut self) -> Drawn {
      if let View::Pick(picker) = &mut self.view {
         picker.show_ticks(&self.groups, &self.selection)?;
      }
      self.show_next()
   }

   fn search(&mut self, query: String) -> Drawn {
      let View::Pick(picker) = &mut self.view else {
         return Ok(());
      };
      let same = picker.query.trim().to_lowercase() == query.trim().to_lowercase();
      picker.query = query;
      if same {
         return Ok(());
      }
      picker.show(&self.groups, &self.selection)
   }

   fn focus(&mut self, at: usize) -> Drawn {
      let (View::Pick(picker), Some(group)) = (&mut self.view, self.groups.get(at)) else {
         return Ok(());
      };
      let searched = !picker.query.is_empty();
      if searched {
         picker.query.clear();
         picker.search.set_input("");
      } else if picker.focused == Some(group.id) {
         return Ok(());
      }
      picker.focused = Some(group.id);
      picker.show(&self.groups, &self.selection)
   }

   fn aim(&mut self, target: Target) -> Drawn {
      self.target = Some(target);
      if let View::Destination(chooser) = &mut self.view {
         chooser.show_target(self.target.as_ref())?;
      }
      self.show_plan()
   }

   fn show_plan(&mut self) -> Drawn {
      if let View::Destination(chooser) = &mut self.view {
         chooser.show_plan(
            self.selection.items.len(),
            self.target.as_ref(),
            &self.options,
         )?;
      }
      self.show_next()
   }

   fn set_option(&mut self, set: impl FnOnce(&mut CloneOptions)) -> Drawn {
      set(&mut self.options);
      if let View::Destination(chooser) = &mut self.view {
         chooser.show_extra_name(&self.options)?;
      }
      self.show_plan()
   }
}

/// Opens the cloner as `init` asks, in place of a window open already.
pub fn open(init: Init) -> Drawn {
   stop_preview();
   let groups = library::groups();
   let selection = Selection::all_from(&groups, init.all_from);
   let progress =
      job_running() || (init.step == Step::Progress && JOB.with_borrow(Option::is_some));
   let step = if progress {
      Step::Progress
   } else if init.step == Step::Destination && !selection.items.is_empty() {
      Step::Destination
   } else {
      Step::Pick
   };

   let opened = (OPENED.get() + 1) % (TAG_GROUPS - TAG_WINDOWS);
   OPENED.set(opened);
   let tag = TAG_WINDOWS + opened;
   let root = Node::create_box(tag, &BoxStyle {
      gap: 16,
      ..plain_box()
   })?;
   // The root's first child is drawn in the title's place, edge to edge.
   let head = container(&BoxStyle {
      gap: 4,
      padding: (24, 0),
      ..plain_box()
   })?;
   put(&head, &text("Clone Sounds", 20, 600, "text-strong")?);
   let subtitle = text("", 14, 400, MUTED)?;
   put(&head, &subtitle);
   put(&root, &head);
   let body = column(0)?;
   put(&root, &body);
   let footer = row(8)?;
   // The subtitle changes with the step, which a dialog's own can't.
   let mounted = open_wide_dialog(
      &Dialog {
         title:    String::new(),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      Some(&footer),
   )?;
   let mut window = Window {
      tag,
      _mounted: mounted,
      root,
      subtitle,
      body,
      footer,
      buttons: Vec::new(),
      step,
      changed: 0,
      init,
      deferred: progress && init.step != Step::Progress,
      groups,
      selection,
      target: None,
      options: CloneOptions::load(),
      view: View::Empty,
   };
   window.show()?;
   drop(WINDOW.replace(Some(window)));
   Ok(())
}

fn close() {
   stop_preview();
   drop(WINDOW.take());
}

fn go(step: Step) {
   stop_preview();
   with_window("showing a step", |window| {
      window.step = step;
      window.show()
   });
}

// What the rest of the plugin tells the window

/// Draws the tiles still to come, for as long as the picker lacks some.
pub async fn draw_rest() {
   let lacks = || {
      WINDOW.with_borrow(|window| {
         window.as_ref().is_some_and(|window| {
            matches!(&window.view, View::Pick(picker) if picker.tiles.len() < picker.shown.len())
         })
      })
   };
   if !lacks() || DRAWING.replace(true) {
      return;
   }
   while lacks() {
      sleep(DRAW_PAUSE).await;
      let drew = WINDOW.with_borrow_mut(|window| {
         let Some(window) = window else {
            return Ok(());
         };
         match &mut window.view {
            View::Pick(picker) => picker.draw_more(&window.groups, &window.selection),
            _ => Ok(()),
         }
      });
      if drew.is_err() {
         drawn("drawing the sounds", drew);
         break;
      }
   }
   DRAWING.set(false);
}

/// The sounds or slots of a server have loaded.
pub fn show_room() {
   with_window("showing the servers' slots", |window| {
      let View::Destination(chooser) = &mut window.view else {
         return Ok(());
      };
      chooser.show_room(window.selection.items.len(), window.target.as_ref())?;
      window.show_plan()
   });
}

/// Has the servers a clone can go to say how full they are, where that is not
/// known for sure.
pub async fn load_room() {
   let choosing = WINDOW.with_borrow(|window| {
      window
         .as_ref()
         .is_some_and(|window| window.step == Step::Destination)
   });
   if choosing {
      library::load_room().await;
   }
}

/// More servers' sounds have loaded.
pub fn show_groups() {
   show_room();
   with_window("showing the servers", |window| {
      let groups = library::groups();
      let View::Pick(picker) = &window.view else {
         window.groups = groups;
         return if window.step == Step::Pick {
            window.show()
         } else {
            Ok(())
         };
      };
      let (focused, query) = (picker.focused, picker.query.clone());
      let (body, mut picker) = Picker::new(&groups, &window.selection, focused)?;
      if !query.is_empty() {
         picker.search.set_input(&query);
         picker.query = query;
         picker.show(&groups, &window.selection)?;
      }
      window.root.remove(&window.body);
      put(&window.root, &body);
      window.body = body;
      window.groups = groups;
      window.view = View::Pick(picker);
      Ok(())
   });
}

/// Sounds are being saved, or no longer.
pub fn show_saving() {
   with_window("showing a save", |window| {
      let View::Pick(picker) = &window.view else {
         return Ok(());
      };
      for tile in &picker.tiles {
         tile.save.update(&save_look())?;
      }
      picker.show_save(&window.selection)
   });
}

pub fn show_playing(sound: u64, on: bool) {
   with_window("showing a preview", |window| {
      let View::Pick(picker) = &window.view else {
         return Ok(());
      };
      for (tile, item) in picker.tiles.iter().zip(&picker.shown) {
         if item.id == sound {
            tile.play.update(&play_look(on))?;
            tile.play_box.update_box(&round(on))?;
         }
      }
      Ok(())
   });
}

pub fn show_volume(volume: f64) {
   with_window("showing the volume", |window| {
      let View::Pick(picker) = &window.view else {
         return Ok(());
      };
      if let Some(slider) = &picker.volume {
         slider.update_slider(&volume_slider(volume))?;
      }
      picker
         .icon
         .update_label(&words(volume_icon(volume), 14, 400, MUTED))?;
      picker
         .percent
         .update_label(&words(&format!("{}%", volume.round()), 12, 400, MUTED))
   });
}

/// Runs `change` on the clone's progress, where it is open.
fn with_progress(change: impl FnOnce(&mut Running, &Job) -> Drawn) {
   with_window("showing the clone", |window| {
      let View::Progress(running) = &mut window.view else {
         return Ok(());
      };
      JOB.with_borrow(|job| job.as_ref().map_or(Ok(()), |job| change(running, job)))
   });
}

pub fn show_job() {
   with_progress(Running::show);
}

/// Time passed, which a wait's countdown shows.
pub fn tick() {
   with_progress(Running::show_title);
}

/// The clone logged an entry.
pub fn show_logged() {
   with_progress(|running, job| {
      if let Some(entry) = job.log.back() {
         running.show_logged(entry)?;
      }
      running.show(job)
   });
}

/// The clone reached another server.
pub fn show_destinations() {
   with_progress(|running, job| running.show_reached(&job.destinations));
}

/// The clone ended.
pub fn show_finished() {
   show_job();
   with_window("showing the clone's end", |window| {
      if window.step == Step::Progress {
         window.show_buttons()
      } else {
         Ok(())
      }
   });
}

// What the user does

/// Starts the clone the window describes.
async fn start() {
   let Some((items, target, options)) = WINDOW.with_borrow(|window| {
      let window = window.as_ref().filter(|window| window.ready())?;
      let target = match window.target.clone()? {
         Target::Create(name) => Target::Create(sanitize_server_name(&name)),
         target => target,
      };
      Some((
         window.selection.items.clone(),
         target,
         window.options.clone(),
      ))
   }) else {
      return;
   };
   options.remember();
   JOB.set(Some(Job::new(items.len())));
   go(Step::Progress);
   run_job(items, target, options).await;
}

/// Back to the first step for another clone, with what is known. What isn't
/// comes after.
async fn restart() {
   let mut focus = None;
   with_window("starting over", |window| {
      let init = window.init;
      focus = init.focus.or(init.all_from);
      window.groups = library::groups();
      let all_from = init.all_from.filter(|_| window.deferred);
      window.selection = Selection::all_from(&window.groups, all_from);
      window.deferred = false;
      window.target = None;
      window.step = if init.step == Step::Destination && !window.selection.items.is_empty() {
         Step::Destination
      } else {
         Step::Pick
      };
      window.show()
   });
   if library::catch_up(focus).await {
      show_groups();
   }
}

/// The first text channel of server `id`, from what the client has saved, else
/// from Discord.
async fn first_channel(id: u64) -> Option<u64> {
   let saved = sql(
      "SELECT k FROM channels WHERE k LIKE ? AND json_extract(CAST(v AS TEXT), '$.type') = 0 \
       ORDER BY json_extract(CAST(v AS TEXT), '$.position') LIMIT 1"
         .to_owned(),
      vec![format!("{id:020}:%")],
   )
   .await
   .ok()
   .and_then(|found| {
      let Stored::Text(key) = found.rows.first()?.first()? else {
         return None;
      };
      key.rsplit(':').next()?.parse::<u64>().ok()
   });
   if saved.is_some() {
      return saved;
   }
   let listed = api(Verb::Get, &format!("/guilds/{id}/channels"), None, false)
      .await
      .ok()?;
   let whole = |channel: &Json, key: &str| channel.get(key).and_then(|value| value.integer());
   listed
      .items()
      .iter()
      .filter(|channel| whole(channel, "type") == Some(0))
      .min_by_key(|channel| whole(channel, "position"))
      .and_then(|channel| channel.get("id")?.unsigned())
}

/// Opens server `id` in Discord. The host's links need a channel, and hand one
/// without to whichever Discord Windows opens them with.
async fn visit(id: u64) {
   close();
   let Some(channel) = first_channel(id).await else {
      write(Level::Info, &format!("server {id} has no channel to open"));
      return;
   };
   if let Err(err) = open_url(&format!("discord://-/channels/{id}/{channel}")) {
      write(
         Level::Warn,
         &format!("couldn't open server {id}: {}", err.name()),
      );
   }
}

async fn press_footer(tag: u32) {
   let Some(step) = WINDOW.with_borrow(|window| {
      let window = window.as_ref()?;
      (now().saturating_sub(window.changed) >= GUARD).then_some(window.step)
   }) else {
      return;
   };
   let running = job_running();
   match (step, tag) {
      (Step::Pick, TAG_LEFT) => close(),
      (Step::Pick, _) => {
         let any = WINDOW.with_borrow(|window| {
            window
               .as_ref()
               .is_some_and(|window| !window.selection.items.is_empty())
         });
         if any {
            go(Step::Destination);
            load_room().await;
         }
      },
      (Step::Destination, TAG_LEFT) => go(Step::Pick),
      (Step::Destination, _) => start().await,
      (Step::Progress, TAG_LEFT) if !running => restart().await,
      (Step::Progress, TAG_RIGHT) if running => cancel_job(),
      (Step::Progress, _) => close(),
   }
}

fn shown(tag: u32, base: u32) -> Option<Item> {
   WINDOW.with_borrow(|window| {
      match &window.as_ref()?.view {
         View::Pick(picker) => picker.shown.get((tag - base) as usize).cloned(),
         _ => None,
      }
   })
}

async fn press(tag: u32) {
   match tag {
      TAG_LEFT | TAG_RIGHT => press_footer(tag).await,
      TAG_SELECT => {
         with_window("ticking the sounds", |window| {
            let View::Pick(picker) = &window.view else {
               return Ok(());
            };
            let on = !picker.all_ticked(&window.selection);
            let items = picker.shown.clone();
            window.tick(&items, on)
         });
      },
      TAG_CLEAR => {
         with_window("unticking the sounds", |window| {
            window.selection = Selection::default();
            window.show_selection()
         });
      },
      TAG_SAVE => {
         let items = WINDOW
            .with_borrow(|window| window.as_ref().map(|window| window.selection.items.clone()));
         save_sounds(items.unwrap_or_default(), PICKED_TITLE).await;
      },
      TAG_CREATE => {
         with_window("choosing a new server", |window| {
            if matches!(window.target, Some(Target::Create(_))) {
               return Ok(());
            }
            window.aim(Target::Create(window.options.overflow_name.clone()))
         });
      },
      TAG_GROUPS..TAG_SERVERS => {
         with_window("showing a server", |window| {
            window.focus((tag - TAG_GROUPS) as usize)
         });
      },
      TAG_SERVERS..TAG_REACHED => {
         with_window("choosing a server", |window| {
            let View::Destination(chooser) = &window.view else {
               return Ok(());
            };
            let id = chooser
               .candidates
               .get((tag - TAG_SERVERS) as usize)
               .map(|(guild, _)| guild.id);
            id.map_or(Ok(()), |id| window.aim(Target::Existing(id)))
         });
      },
      TAG_REACHED..TAG_TILES => {
         let id = JOB.with_borrow(|job| {
            job.as_ref()?
               .destinations
               .get((tag - TAG_REACHED) as usize)
               .map(|server| server.id)
         });
         if let Some(id) = id {
            visit(id).await;
         }
      },
      TAG_TILES..TAG_PLAYS => {
         if let Some(item) = shown(tag, TAG_TILES) {
            with_window("ticking a sound", |window| {
               let on = !window.selection.holds(&item);
               window.tick(&[item], on)
            });
         }
      },
      TAG_PLAYS..TAG_SAVES => {
         if let Some(item) = shown(tag, TAG_PLAYS) {
            toggle_preview(item).await;
         }
      },
      TAG_SAVES.. => {
         if let Some(item) = shown(tag, TAG_SAVES) {
            let name = item.name.clone();
            save_sounds(vec![item], &name).await;
         }
      },
      _ => {},
   }
}

fn typed(tag: u32, value: String) {
   match tag {
      TAG_VOLUME => set_preview_volume(&value),
      TAG_SEARCH => with_window("searching sounds", |window| window.search(value)),
      TAG_FILTER => {
         with_window("searching servers", |window| {
            let View::Destination(chooser) = &mut window.view else {
               return Ok(());
            };
            chooser.filter = value;
            chooser.show_servers(window.selection.items.len(), window.target.as_ref())
         });
      },
      TAG_SERVER_NAME => {
         with_window("naming the new server", |window| {
            if matches!(window.target, Some(Target::Create(_))) {
               window.target = Some(Target::Create(value.chars().take(100).collect()));
            }
            window.show_next()
         });
      },
      TAG_OVERFLOW_NAME => {
         with_window("naming extra servers", |window| {
            window.set_option(|options| options.overflow_name = value.chars().take(95).collect())
         });
      },
      _ => {},
   }
}

pub async fn event(tag: u32, event: Event) {
   match event {
      Event::Dismissed => {
         let ours =
            WINDOW.with_borrow(|window| window.as_ref().is_some_and(|window| window.tag == tag));
         if ours {
            close();
         }
      },
      Event::Press => press(tag).await,
      Event::Input(value) | Event::Submit(value) => typed(tag, value),
      Event::Toggled(on) => {
         with_window("changing an option", |window| {
            window.set_option(|options| {
               match tag {
                  TAG_SKIP => options.skip = on,
                  TAG_EMOJIS => options.emojis = on,
                  TAG_OVERFLOW => options.overflow = on,
                  _ => {},
               }
            })
         });
      },
      _ => {},
   }
   draw_rest().await;
}
