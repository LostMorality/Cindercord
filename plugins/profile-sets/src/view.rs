//! The page, laid out as the original lays out its settings tab.

use std::{
   collections::HashMap,
   hash::{
      DefaultHasher,
      Hash,
      Hasher,
   },
   time::Duration,
};

use crate::{
   Busy,
   State,
   encoding,
   preset::{
      Preset,
      Section,
   },
   sunbird::plugin::{
      files::show_picture,
      host::local_offset,
      types::Icon,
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
         Select,
         SelectEntry,
         UiError,
         open_page,
      },
   },
};

pub const PAGE: u32 = 1;
pub const MAIN: u32 = 2;
pub const SERVER: u32 = 3;
pub const PICK_SERVER: u32 = 4;
pub const NAME: u32 = 5;
pub const SAVE: u32 = 6;
pub const SEARCH: u32 = 7;
pub const RANDOM: u32 = 8;
pub const IMPORT: u32 = 9;
pub const EXPORT: u32 = 10;
pub const PREVIOUS: u32 = 11;
pub const NEXT: u32 = 12;
pub const PAGE_NUMBER: u32 = 13;
pub const RESET: u32 = 14;
pub const APPLY: u32 = 15;
pub const OPENED: u32 = 16;
/// Nothing listens to these.
const PLAIN: u32 = 99;

/// What a row's tag stands for, with the preset's index below it.
pub const ROW: u32 = 10_000;
pub const LOAD: u32 = 1;
pub const RENAME: u32 = 2;
pub const UPDATE: u32 = 3;
pub const MOVE_UP: u32 = 4;
pub const MOVE_DOWN: u32 = 5;
pub const MOVE_FIRST: u32 = 6;
pub const DELETE: u32 = 7;
pub const RENAME_TEXT: u32 = 8;

pub const PER_PAGE: usize = 5;
const SECTION_WIDTH: u32 = 660;
/// Decoded pictures Phoenix keeps for the page before they are shown again.
const MAX_PICTURES: usize = 64 * 1024 * 1024;

const DOTS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20" fill="currentColor"><path d="M10 3a1.5 1.5 0 110 3 1.5 1.5 0 010-3zm0 5a1.5 1.5 0 110 3 1.5 1.5 0 010-3zm0 5a1.5 1.5 0 110 3 1.5 1.5 0 010-3z"/></svg>"##;

const ROW_BOX: BoxStyle = BoxStyle {
   row:          true,
   gap:          0,
   align:        Align::Center,
   justify:      Justify::Start,
   wrap:         false,
   fill:         false,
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
};

const COLUMN_BOX: BoxStyle = BoxStyle {
   row: false,
   align: Align::Stretch,
   ..ROW_BOX
};

fn bar(colored: &str) -> Option<String> {
   Some(colored.to_owned())
}

/// A part of the page drawn anew as a whole.
struct Region {
   slot: Node,
   top:  Vec<Node>,
   kept: Vec<Node>,
}

impl Region {
   fn new(parent: &Node, style: &BoxStyle) -> Result<Self, UiError> {
      let slot = Node::create_box(PLAIN, style)?;
      parent.insert(&slot, None);
      Ok(Self {
         slot,
         top: Vec::new(),
         kept: Vec::new(),
      })
   }

   fn clear(&mut self) {
      for node in self.top.drain(..) {
         self.slot.remove(&node);
      }
      self.kept.clear();
   }

   fn add(&mut self, node: Node) {
      self.slot.insert(&node, None);
      self.top.push(node);
   }

   /// Puts `child` inside `parent`, one of this region's nodes.
   fn put(&mut self, parent: &Node, child: Node) {
      parent.insert(&child, None);
      self.kept.push(child);
   }
}

pub struct View {
   _mounted: Mounted,
   _root:    Node,
   _kept:    Vec<Node>,
   main:     Node,
   server:   Node,
   picker:   Region,
   name:     Node,
   actions:  Region,
   rows:     Region,
   pager:    Region,
   arrows:   Option<(Node, Node)>,
   number:   Option<Node>,
   end:      Region,
   changes:  Region,
}

/// Pictures already handed to Phoenix, by their data link's hash.
#[derive(Default)]
pub struct Pictures {
   links: HashMap<u64, String>,
   bytes: usize,
}

impl Pictures {
   fn link(&mut self, picture: Option<String>, me: u64) -> String {
      picture
         .and_then(|picture| self.shown(picture))
         .unwrap_or_else(|| {
            format!(
               "https://cdn.discordapp.com/embed/avatars/{}.png",
               (me >> 22) % 6
            )
         })
   }

   fn shown(&mut self, picture: String) -> Option<String> {
      if picture.starts_with("https://") {
         return Some(picture);
      }
      let mut hasher = DefaultHasher::new();
      picture.hash(&mut hasher);
      let key = hasher.finish();
      if let Some(link) = self.links.get(&key) {
         return Some(link.clone());
      }
      let (_, data) = picture.strip_prefix("data:")?.split_once(";base64,")?;
      let bytes = encoding::decode(data)?;
      if self.bytes + bytes.len() > MAX_PICTURES {
         *self = Self::default();
      }
      self.bytes += bytes.len();
      let link = show_picture(&bytes).ok()?;
      self.links.insert(key, link.clone());
      Some(link)
   }
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(PLAIN, &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
}

fn button(tag: u32, label: &str, style: ButtonStyle, disabled: bool) -> Result<Node, UiError> {
   Node::create(tag, &pressed(label, style, disabled))
}

fn pressed(label: &str, style: ButtonStyle, disabled: bool) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style,
      active: false,
      disabled,
   })
}

const fn chosen(on: bool) -> ButtonStyle {
   if on {
      ButtonStyle::Primary
   } else {
      ButtonStyle::Secondary
   }
}

fn input(initial: &str, placeholder: &str) -> Component {
   Component::Input(Input {
      initial:     initial.to_owned(),
      placeholder: placeholder.to_owned(),
      style:       InputStyle::Plain,
      multiline:   false,
   })
}

const fn name_hint(searching: bool) -> &'static str {
   if searching {
      "Search profiles..."
   } else {
      "Profile Name"
   }
}

fn rule() -> Result<Node, UiError> {
   Node::create_box(PLAIN, &BoxStyle {
      fill: true,
      height: Some(1),
      margin: (16, 16),
      background: bar("background-modifier-accent"),
      ..ROW_BOX
   })
}

/// A moment as the original writes it, like "Dec 20, 2026 at 05:07 PM".
fn moment(at: u64) -> String {
   const MONTHS: [&str; 12] = [
      "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
   ];
   let seconds = Duration::from_millis(at).as_secs() as i64;
   let local = seconds + i64::from(local_offset(at).unwrap_or(0));
   let (year, month, day) = date(local.div_euclid(86_400));
   let minutes = local.rem_euclid(86_400) / 60;
   let (hour, minute) = (minutes / 60, minutes % 60);
   let half = if hour < 12 { "AM" } else { "PM" };
   let hour = if hour % 12 == 0 { 12 } else { hour % 12 };
   format!(
      "{} {day}, {year} at {hour:02}:{minute:02} {half}",
      MONTHS[month]
   )
}

/// The Gregorian year, month from 0 and day, `days` after the Unix epoch.
const fn date(days: i64) -> (i64, usize, i64) {
   let days = days + 719_468;
   let era = days.div_euclid(146_097);
   let of_era = days.rem_euclid(146_097);
   let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
   let of_year = of_era - (365 * year + year / 4 - year / 100);
   let shifted = (5 * of_year + 2) / 153;
   let day = of_year - (153 * shifted + 2) / 5 + 1;
   let month = (shifted + 2) % 12;
   let year = year + era * 400 + (month < 2) as i64;
   (year, month as usize, day)
}

impl View {
   pub fn open(state: &mut State) -> Result<Self, UiError> {
      let root = Node::create_box(PAGE, &BoxStyle {
         fill: true,
         ..COLUMN_BOX
      })?;
      let mut kept = Vec::new();
      let mut put = |parent: &Node, child: Node| {
         parent.insert(&child, None);
         kept.push(child);
      };

      let switch = Node::create_box(PLAIN, &BoxStyle {
         gap: 8,
         margin: (0, 16),
         ..ROW_BOX
      })?;
      let main = button(MAIN, "Main Profile", ButtonStyle::Primary, false)?;
      let server = button(SERVER, "Server Profiles", ButtonStyle::Secondary, false)?;
      switch.insert(&main, None);
      switch.insert(&server, None);
      put(&root, switch);
      let picker = Region::new(&root, &COLUMN_BOX)?;

      let section = Node::create_box(PLAIN, &BoxStyle {
         fill: true,
         max_width: Some(SECTION_WIDTH),
         margin: (0, 20),
         ..COLUMN_BOX
      })?;
      let heading = Node::create_box(PLAIN, &BoxStyle {
         margin: (0, 8),
         ..ROW_BOX
      })?;
      put(&heading, label("Saved Profiles", 16, 600, "header-primary")?);
      put(&section, heading);
      let field = Node::create_box(PLAIN, &BoxStyle {
         fill: true,
         max_width: Some(500),
         margin: (0, 12),
         ..COLUMN_BOX
      })?;
      let name = Node::create(NAME, &input(&state.name, name_hint(state.searching)))?;
      field.insert(&name, None);
      put(&section, field);
      let actions = Region::new(&section, &BoxStyle {
         gap: 8,
         wrap: true,
         margin: (0, 12),
         ..ROW_BOX
      })?;
      let rows = Region::new(&section, &COLUMN_BOX)?;
      let pager = Region::new(&section, &COLUMN_BOX)?;
      let end = Region::new(&section, &COLUMN_BOX)?;
      put(&root, section);
      let changes = Region::new(&root, &COLUMN_BOX)?;

      let mounted = open_page("Profile Sets", &root)?;
      let mut view = Self {
         _mounted: mounted,
         _root: root,
         _kept: kept,
         main,
         server,
         picker,
         name,
         actions,
         rows,
         pager,
         arrows: None,
         number: None,
         end,
         changes,
      };
      view.draw(state)?;
      Ok(view)
   }

   /// Draws everything but the name field, whose text Phoenix holds.
   pub fn draw(&mut self, state: &mut State) -> Result<(), UiError> {
      self.draw_section(state)?;
      self.draw_actions(state)?;
      self.draw_rows(state)?;
      self.draw_pager(state)?;
      self.draw_end(state)?;
      self.draw_changes(state)
   }

   pub fn set_name(&self, name: &str) {
      self.name.set_input(name);
   }

   pub fn set_page_number(&self, page: usize) {
      if let Some(number) = &self.number {
         number.set_input(&page.to_string());
      }
   }

   fn draw_section(&mut self, state: &State) -> Result<(), UiError> {
      let server = state.section == Section::Server;
      self
         .main
         .update(&pressed("Main Profile", chosen(!server), false))?;
      self
         .server
         .update(&pressed("Server Profiles", chosen(server), false))?;
      self
         .name
         .update(&input(&state.name, name_hint(state.searching)))?;
      self.picker.clear();
      if !server {
         return Ok(());
      }
      if state.guilds.is_empty() {
         let text = label("You are not in any servers yet.", 14, 400, "text-muted")?;
         let line = Node::create_box(PLAIN, &BoxStyle {
            margin: (0, 16),
            ..ROW_BOX
         })?;
         self.picker.put(&line, text);
         self.picker.add(line);
         return Ok(());
      }
      let choice = Node::create_select(PICK_SERVER, &Select {
         entries:  state
            .guilds
            .iter()
            .map(|(id, name)| {
               SelectEntry {
                  value: id.to_string(),
                  label: name.clone(),
               }
            })
            .collect(),
         selected: state.guild.map(|id| id.to_string()),
      })?;
      let field = Node::create_box(PLAIN, &BoxStyle {
         fill: true,
         max_width: Some(300),
         margin: (0, 16),
         ..COLUMN_BOX
      })?;
      self.picker.put(&field, choice);
      self.picker.add(field);
      Ok(())
   }

   pub fn draw_actions(&mut self, state: &State) -> Result<(), UiError> {
      let has = !state.presets.is_empty();
      let usable = state.usable();
      self.actions.clear();
      if !state.searching || !has {
         let saving = state.busy == Busy::Saving;
         let save = button(
            SAVE,
            if saving { "Saving..." } else { "Save Profile" },
            ButtonStyle::Primary,
            saving || !usable || state.name.trim().is_empty(),
         )?;
         let wide = Node::create_box(PLAIN, &BoxStyle {
            min_width: Some(120),
            ..COLUMN_BOX
         })?;
         self.actions.put(&wide, save);
         self.actions.add(wide);
      }
      if has {
         let text = if state.searching { "Cancel Search" } else { "Search" };
         self
            .actions
            .add(button(SEARCH, text, chosen(state.searching), false)?);
      }
      for (tag, text, disabled) in [
         (RANDOM, "Random", !has || !usable),
         (IMPORT, "Import", !usable),
         (EXPORT, "Export All", false),
      ] {
         self
            .actions
            .add(button(tag, text, ButtonStyle::Secondary, disabled)?);
      }
      Ok(())
   }

   pub fn draw_rows(&mut self, state: &mut State) -> Result<(), UiError> {
      self.rows.clear();
      if state.presets.is_empty() {
         return Ok(());
      }
      let list = Node::create_box(PLAIN, &BoxStyle {
         gap: 4,
         fill: true,
         max_width: Some(SECTION_WIDTH),
         padding: (12, 12),
         margin: (0, 12),
         background: bar("background-secondary"),
         border: bar("background-modifier-accent"),
         border_width: 2,
         radius: 8,
         ..COLUMN_BOX
      })?;
      let found = state.found();
      let from = state.page * PER_PAGE;
      for index in found.into_iter().skip(from).take(PER_PAGE) {
         self.draw_row(&list, state, index)?;
      }
      self.rows.add(list);
      Ok(())
   }

   fn draw_row(&mut self, list: &Node, state: &mut State, index: usize) -> Result<(), UiError> {
      let preset = &state.presets[index];
      let tag = |what: u32| what * ROW + index as u32;
      let renaming = state.renaming.as_ref().filter(|(at, _)| *at == index);
      let selected = renaming.is_none() && state.selected == Some(index);
      let size = state.avatar_size;
      let row = Node::create_box(tag(LOAD), &BoxStyle {
         gap: 8,
         justify: Justify::Between,
         fill: true,
         max_width: Some(300),
         padding: (12, 10),
         background: bar(if selected {
            "background-modifier-selected"
         } else {
            "background-primary"
         }),
         border_width: 2,
         radius: 6,
         hover: Some(BoxHover {
            background: bar("background-modifier-hover"),
            border:     bar("background-modifier-accent"),
            opacity:    1.0,
         }),
         pressable: renaming.is_none(),
         ..ROW_BOX
      })?;
      let left = Node::create_box(PLAIN, &BoxStyle { gap: 12, ..ROW_BOX })?;
      let ring = Node::create_box(PLAIN, &BoxStyle {
         border: bar("background-tertiary"),
         border_width: 2,
         radius: size / 2 + 2,
         ..ROW_BOX
      })?;
      let link = state
         .pictures
         .link(preset.parts.text("avatarDataUrl"), state.me);
      let avatar = Node::create_avatar(PLAIN, &link, size)?;
      self.rows.put(&ring, avatar);
      self.rows.put(&left, ring);

      // What the row's width leaves beside its padding, borders, picture and dots.
      let words = Node::create_box(PLAIN, &BoxStyle {
         gap: 2,
         width: Some(300 - 28 - (size + 4) - 12 - 8 - 20),
         ..COLUMN_BOX
      })?;
      if let Some((_, text)) = renaming {
         let field = Node::create(tag(RENAME_TEXT), &input(text, ""))?;
         self.rows.put(&words, field);
      } else {
         let name = Node::create_label(PLAIN, &Label {
            text:    preset.name.clone(),
            size:    15,
            weight:  600,
            color:   bar("header-primary"),
            opacity: 1.0,
            clip:    true,
         })?;
         self.rows.put(&words, name);
      }
      let time = Node::create_label(PLAIN, &Label {
         text:    moment(preset.timestamp),
         size:    12,
         weight:  500,
         color:   bar("text-default"),
         opacity: 0.8,
         clip:    true,
      })?;
      self.rows.put(&words, time);
      self.rows.put(&left, words);
      self.rows.put(&row, left);
      self.draw_menu(&row, state, index)?;
      self.rows.put(list, row);
      Ok(())
   }

   fn draw_menu(&mut self, row: &Node, state: &State, index: usize) -> Result<(), UiError> {
      let tag = |what: u32| what * ROW + index as u32;
      let menu = Node::create_click_menu(PLAIN)?;
      let dots = Node::create_box(PLAIN, &BoxStyle {
         opacity: 0.7,
         hover: Some(BoxHover {
            background: None,
            border:     None,
            opacity:    1.0,
         }),
         ..ROW_BOX
      })?;
      self
         .rows
         .put(&dots, Node::create(PLAIN, &Component::Icon(Icon::Svg(DOTS.to_owned())))?);
      self.rows.put(&menu, dots);

      let (up, down) = (index > 0, index + 1 < state.presets.len());
      let first = state.page > 0;
      let entries = [
         Some((RENAME, "Rename")),
         Some((UPDATE, "Update")),
         None,
         up.then_some((MOVE_UP, "Move Up")),
         down.then_some((MOVE_DOWN, "Move Down")),
         first.then_some((MOVE_FIRST, "Move to Page 1")),
      ];
      for (at, entry) in entries.into_iter().enumerate() {
         let node = match entry {
            Some((what, text)) => button(tag(what), text, ButtonStyle::Ghost, false)?,
            None if at == 2 => Node::create(PLAIN, &Component::Divider)?,
            None => continue,
         };
         self.rows.put(&menu, node);
      }
      if up || down || first {
         self
            .rows
            .put(&menu, Node::create(PLAIN, &Component::Divider)?);
      }
      let delete = button(tag(DELETE), "Delete", ButtonStyle::Danger, false)?;
      self.rows.put(&menu, delete);
      self.rows.put(row, menu);
      Ok(())
   }

   /// The arrows alone, so the page number being typed in stays as it is.
   pub fn draw_arrows(&self, state: &State) -> Result<(), UiError> {
      let Some((previous, next)) = &self.arrows else {
         return Ok(());
      };
      let secondary = ButtonStyle::Secondary;
      previous.update(&pressed("\u{2190}", secondary, state.page == 0))?;
      next.update(&pressed(
         "\u{2192}",
         secondary,
         state.page + 1 >= state.pages(),
      ))
   }

   pub fn draw_pager(&mut self, state: &State) -> Result<(), UiError> {
      self.pager.clear();
      self.arrows = None;
      self.number = None;
      if state.found().len() <= PER_PAGE {
         return Ok(());
      }
      let previous = button(PREVIOUS, "\u{2190}", ButtonStyle::Secondary, false)?;
      let next = button(NEXT, "\u{2192}", ButtonStyle::Secondary, false)?;
      let line = Node::create_box(PLAIN, &BoxStyle {
         gap: 8,
         justify: Justify::Center,
         fill: true,
         width: (state.section == Section::Server).then_some(300),
         margin: (12, 0),
         ..ROW_BOX
      })?;
      let page = Node::create_box(PLAIN, &BoxStyle { gap: 4, ..ROW_BOX })?;
      let field = Node::create_box(PLAIN, &BoxStyle {
         width: Some(48),
         ..COLUMN_BOX
      })?;
      let number = Node::create(PAGE_NUMBER, &input(&(state.page + 1).to_string(), ""))?;
      field.insert(&number, None);
      self.pager.put(&page, field);
      let of = label(&format!("/ {}", state.pages()), 14, 500, "text-default")?;
      self.pager.put(&page, of);
      line.insert(&previous, None);
      self.pager.put(&line, page);
      line.insert(&next, None);
      self.pager.add(line);
      self.arrows = Some((previous, next));
      self.number = Some(number);
      self.draw_arrows(state)
   }

   fn draw_end(&mut self, state: &State) -> Result<(), UiError> {
      self.end.clear();
      let rules = 1
         + usize::from(!state.presets.is_empty())
         + usize::from(state.section == Section::Server);
      for _ in 0..rules {
         self.end.add(rule()?);
      }
      Ok(())
   }

   /// What stands in for the unsaved changes bar of Discord's own profile page,
   /// where the original leaves a loaded preset.
   pub fn draw_changes(&mut self, state: &State) -> Result<(), UiError> {
      self.changes.clear();
      if state.pending.is_none() {
         return Ok(());
      }
      let saving = state.busy == Busy::Applying;
      let line = Node::create_box(PLAIN, &BoxStyle {
         gap: 16,
         justify: Justify::Between,
         fill: true,
         max_width: Some(SECTION_WIDTH),
         padding: (16, 10),
         background: bar("background-floating"),
         border: bar("background-modifier-accent"),
         border_width: 1,
         radius: 8,
         ..ROW_BOX
      })?;
      let text = label(
         "Careful, you have unsaved changes!",
         16,
         500,
         "header-primary",
      )?;
      self.changes.put(&line, text);
      let buttons = Node::create_box(PLAIN, &BoxStyle { gap: 8, ..ROW_BOX })?;
      let reset = button(RESET, "Reset", ButtonStyle::Ghost, saving)?;
      self.changes.put(&buttons, reset);
      let text = if saving { "Saving..." } else { "Save Changes" };
      let apply = button(APPLY, text, ButtonStyle::Primary, saving)?;
      self.changes.put(&buttons, apply);
      self.changes.put(&line, buttons);
      self.changes.add(line);
      Ok(())
   }
}

/// Whether `preset` is in what the search field holds.
pub fn matches(preset: &Preset, search: &str) -> bool {
   preset.name.to_lowercase().contains(&search.to_lowercase())
}
