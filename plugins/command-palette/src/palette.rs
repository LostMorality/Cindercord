//! The open palette: which page shows, what is selected, and its drawing.

use crate::{
   ACTION,
   BACK,
   OUTSIDE,
   OVERLAY,
   ROW,
   SEARCH,
   calc,
   commands::{
      Act,
      Action,
      Page,
      Picture,
      Row,
      Shape,
      Tail,
      commands,
      page_actions,
      sum_row,
   },
   form::Form,
   icons::Glyph,
   look::{
      BACKGROUND,
      BOX,
      BRIGHT,
      Drawn,
      ELEVATED,
      FOOTER,
      HAIRLINE,
      LINE,
      MUTED,
      RAISED,
      SELECTION,
      SOFT,
      Slot,
      TEXT,
      WIDTH,
      around,
      boxed,
      chip,
      follow,
      glyph,
      hovered,
      input,
      keys,
      label,
      line,
      rule,
      scrolled,
      some,
      words,
   },
   rank,
   store::Store,
   sunbird::plugin::{
      appearance::{
         Look,
         element_rules,
      },
      host::{
         now,
         running_on,
      },
      types::Platform,
      ui::{
         Align,
         BoxShadow,
         BoxStyle,
         Justify,
         Label,
         Layer,
         Mounted,
         Node,
         UiError,
         open_dimmed_overlay,
      },
   },
};

/// The most the palette takes, its header and footer included.
const HEIGHT: u32 = 480;
const HEADER: u32 = 56;
const BAR: u32 = 41;
const LIST: u32 = HEIGHT - HEADER - BAR - 3;
const ROW_HEIGHT: u32 = 40;
const TITLE_HEIGHT: u32 = 30;
const ACTION_HEIGHT: u32 = 36;
/// The most the rows of the Actions list take, and the room it needs besides.
const ACTIONS: u32 = 260;
const ACTIONS_FRAME: u32 = 60;
/// How many rows fit under the search box, their sections' names included.
const VISIBLE: usize = 7;
const VISIBLE_ACTIONS: usize = 7;
/// The most rows drawn at once.
const MOST: usize = 200;
const SUGGESTIONS: usize = 6;
/// How dark Discord gets behind it, in percent.
const DIM: u8 = 45;
/// The search box has no frame of its own.
const FRAMELESS: &str = "#workspace > TextInput::box { background: transparent; border-color: transparent; }";
/// How long the search box has to have been empty for Backspace to go back.
const EMPTY_MS: u64 = 150;

struct Section {
   title: Option<&'static str>,
   rows:  Vec<Row>,
}

/// What is drawn of a row, to mark it without drawing all of them again.
struct Mark {
   frame: Node,
   name:  Node,
}

pub struct Palette {
   pub pages:     Vec<Page>,
   pub query:     String,
   emptied:       u64,
   expanded:      bool,
   selected:      usize,
   first:         usize,
   actions:       Option<usize>,
   first_action:  usize,
   /// The command a hotkey is being recorded for.
   pub recording: Option<String>,
   pins:          Vec<String>,
   items:         Vec<Row>,
   sections:      Vec<Section>,
   pub form:      Option<Form>,
   marks:         Vec<Mark>,
   search:        Option<Node>,
   /// Takes the frame off `search`.
   frameless:     Option<Look>,
   header:        Slot,
   lower:         Slot,
   filler:        Slot,
   footer:        Slot,
   mac:           bool,
   _root:         Node,
   _shown:        Mounted,
}

/// The sections of `rows`, in the order they first come up.
fn grouped(rows: impl Iterator<Item = (&'static str, Row)>) -> Vec<Section> {
   let mut sections: Vec<Section> = Vec::new();
   for (title, row) in rows {
      if let Some(section) = sections
         .iter_mut()
         .find(|section| section.title == Some(title))
      {
         section.rows.push(row);
      } else {
         sections.push(Section {
            title: Some(title),
            rows:  vec![row],
         });
      }
   }
   sections
}

fn row_style(selected: bool) -> BoxStyle {
   BoxStyle {
      gap: 12,
      height: Some(ROW_HEIGHT),
      padding: (10, 0),
      background: selected.then(|| SELECTION.to_owned()),
      radius: 10,
      hover: hovered(SELECTION),
      pressable: true,
      ..LINE
   }
}

fn action_style(selected: bool) -> BoxStyle {
   BoxStyle {
      gap: 10,
      height: Some(ACTION_HEIGHT),
      padding: (8, 0),
      background: selected.then(|| SELECTION.to_owned()),
      radius: 8,
      hover: hovered(SELECTION),
      pressable: true,
      ..LINE
   }
}

/// A shadow `y` pixels under what throws it.
fn below(y: i32, blur: i32, color: &str) -> BoxShadow {
   BoxShadow {
      x: 0,
      y,
      blur,
      spread: 0,
      color: color.to_owned(),
      inset: false,
   }
}

const fn bright(selected: bool) -> &'static str {
   if selected { BRIGHT } else { TEXT }
}

impl Palette {
   pub fn open(store: &Store, expanded: bool) -> Result<Self, UiError> {
      let root = Node::create_box(OVERLAY, &BoxStyle {
         width: Some(WIDTH),
         fill: false,
         ..BOX
      })?;
      let card = boxed(&BoxStyle {
         background: some(BACKGROUND),
         border: some(HAIRLINE),
         border_width: 1,
         radius: 14,
         ..BOX
      })?;
      card.set_box_shadow(&[below(4, 16, "#00000059"), below(20, 60, "#00000080")])?;
      let (header, lower, filler) = (Slot::new()?, Slot::new()?, Slot::new()?);
      card.insert(&header.place, None);
      card.insert(&lower.place, None);
      root.insert(&card, None);
      root.insert(&filler.place, None);
      let mut palette = Self {
         pages: Vec::new(),
         query: String::new(),
         emptied: 0,
         expanded,
         selected: 0,
         first: 0,
         actions: None,
         first_action: 0,
         recording: None,
         pins: Vec::new(),
         items: Vec::new(),
         sections: Vec::new(),
         form: None,
         marks: Vec::new(),
         search: None,
         frameless: None,
         header,
         lower,
         filler,
         footer: Slot::new()?,
         mac: running_on() == Platform::Macos,
         _shown: open_dimmed_overlay(&root, DIM)?,
         _root: root,
      };
      palette.show(store)?;
      Ok(palette)
   }

   pub fn page(&self) -> Option<&Page> {
      self.pages.last()
   }

   pub fn shape(&self) -> Option<Shape> {
      self.page().map(Page::shape)
   }

   /// Shows `page` over the one before, with what was read for it.
   pub fn push(
      &mut self,
      page: Page,
      items: Vec<Row>,
      form: Option<Form>,
      store: &Store,
   ) -> Result<(), UiError> {
      self.pages.push(page);
      self.items = items;
      self.form = form;
      self.show(store)
   }

   /// Back to the page before, with what was read for it.
   pub fn pop(&mut self, items: Vec<Row>, store: &Store) -> Result<(), UiError> {
      self.pages.pop();
      self.items = items;
      self.form = None;
      self.show(store)
   }

   /// Starts the page on top afresh.
   fn show(&mut self, store: &Store) -> Result<(), UiError> {
      self.query.clear();
      self.emptied = now();
      self.selected = 0;
      self.first = 0;
      self.actions = None;
      self.draw_header()?;
      self.refresh(store)
   }

   /// Puts newly read rows in place of the page's.
   pub fn replace(&mut self, items: Vec<Row>, store: &Store) -> Result<(), UiError> {
      self.items = items;
      self.refresh(store)
   }

   pub fn search(&mut self, query: String, store: &Store) -> Result<(), UiError> {
      if query.is_empty() && !self.query.is_empty() {
         self.emptied = now();
      }
      self.query = query;
      self.selected = 0;
      self.first = 0;
      self.refresh(store)
   }

   /// Works out the rows again and draws them.
   pub fn refresh(&mut self, store: &Store) -> Result<(), UiError> {
      self.pins.clone_from(&store.pins);
      self.sections = self.find(store);
      let rows = self.rows().count();
      self.selected = self.selected.min(rows.saturating_sub(1));
      self.draw()
   }

   fn find(&self, store: &Store) -> Vec<Section> {
      let query = self.query.trim();
      match self.shape() {
         Some(Shape::List) => {
            let rows = rank::filter(query, self.items.clone(), |query, row| row.score(query));
            if rows.is_empty() {
               Vec::new()
            } else {
               vec![Section { title: None, rows }]
            }
         },
         Some(_) => Vec::new(),
         None if !query.is_empty() => {
            let mut sections = calc::answer(query)
               .map(|answer| {
                  Section {
                     title: Some("Calculator"),
                     rows:  vec![sum_row(query, answer)],
                  }
               })
               .into_iter()
               .collect::<Vec<_>>();
            let ranked = rank::commands(query, commands(store), store);
            sections.extend(grouped(
               ranked
                  .into_iter()
                  .map(|command| (command.section, command.row(store))),
            ));
            sections
         },
         None if self.expanded => {
            let mut rest = commands(store);
            let mut take = |ids: &[String], most: usize| {
               let mut rows = Vec::new();
               for id in ids {
                  if rows.len() < most
                     && let Some(at) = rest.iter().position(|command| command.id == *id)
                  {
                     rows.push(rest.remove(at).row(store));
                  }
               }
               rows
            };
            let mut sections = Vec::new();
            for (title, rows) in [
               ("Pinned", take(&store.pins, usize::MAX)),
               ("Suggestions", take(&store.most_used(), SUGGESTIONS)),
            ] {
               if !rows.is_empty() {
                  sections.push(Section {
                     title: Some(title),
                     rows,
                  });
               }
            }
            sections.extend(grouped(
               rest
                  .into_iter()
                  .map(|command| (command.section, command.row(store))),
            ));
            sections
         },
         None => Vec::new(),
      }
   }

   fn rows(&self) -> impl Iterator<Item = &Row> {
      self.sections.iter().flat_map(|section| &section.rows)
   }

   pub fn row(&self, index: usize) -> Option<&Row> {
      self.rows().nth(index)
   }

   fn chosen(&self) -> Option<&Row> {
      self.row(self.selected)
   }

   pub fn select(&mut self, index: usize) {
      self.selected = index;
   }

   /// What Enter runs, or Ctrl+Enter with `second`, and its command.
   pub fn main_action(&self, second: bool) -> Option<(Action, Option<String>)> {
      if let Some(at) = self.actions {
         return self.action(at);
      }
      if self.shape() == Some(Shape::Detail) {
         return Some((page_actions(self.page()?).into_iter().next()?, None));
      }
      let row = self.chosen()?;
      let action = row
         .actions
         .get(usize::from(second))
         .or_else(|| row.actions.first())?;
      Some((action.clone(), row.command.clone()))
   }

   /// Action `at` of the Actions list, and its command.
   pub fn action(&self, at: usize) -> Option<(Action, Option<String>)> {
      let action = self.list_actions().into_iter().nth(at)?;
      Some((action, self.chosen().and_then(|row| row.command.clone())))
   }

   fn list_actions(&self) -> Vec<Action> {
      match self.page() {
         Some(page) if page.shape() == Shape::Detail => return page_actions(page),
         Some(page) if page.shape() == Shape::Form => return Vec::new(),
         _ => {},
      }
      let Some(row) = self.chosen() else {
         return Vec::new();
      };
      let mut actions = row.actions.clone();
      if let (Some(command), Tail::Command(_, hotkey)) = (&row.command, &row.tail) {
         actions.extend([
            Action::new(
               if self.pins.contains(command) {
                  "Unpin Command"
               } else {
                  "Pin Command"
               },
               Some(Glyph::Pin),
               Act::Pin(command.clone()),
            ),
            Action::new(
               "Set Alias",
               Some(Glyph::Pencil),
               Act::Open(Page::Alias {
                  command: command.clone(),
                  title:   row.label.clone(),
               }),
            ),
            Action::new(
               if hotkey.is_some() {
                  "Change Hotkey"
               } else {
                  "Record Hotkey"
               },
               Some(Glyph::Keyboard),
               Act::Record(command.clone()),
            ),
         ]);
      }
      actions
   }

   /// Opens or closes the Actions list.
   pub fn toggle_actions(&mut self) -> Result<(), UiError> {
      if self.list_actions().is_empty() {
         return Ok(());
      }
      self.actions = match self.actions {
         Some(_) => None,
         None => Some(0),
      };
      self.first_action = 0;
      self.draw()
   }

   pub fn close_actions(&mut self) -> bool {
      self.actions.take().is_some()
   }

   pub fn actions_open(&self) -> bool {
      self.actions.is_some()
   }

   /// Empties the search box, and whether anything was in it.
   pub fn clear(&mut self, store: &Store) -> Result<bool, UiError> {
      if self.query.is_empty() {
         return Ok(false);
      }
      if let Some(search) = &self.search {
         search.set_input("");
      }
      self.expanded = false;
      self.search(String::new(), store)?;
      Ok(true)
   }

   /// Whether Backspace was pressed in a search box that was already empty.
   pub fn backs_out(&self) -> bool {
      self.shape() == Some(Shape::List)
         && self.actions.is_none()
         && self.query.is_empty()
         && now().saturating_sub(self.emptied) > EMPTY_MS
   }

   /// Moves the selection one down or up.
   pub fn step(&mut self, down: bool, store: &Store) -> Result<(), UiError> {
      let moved = |at: usize, count: usize| {
         if down {
            (at + 1).min(count.saturating_sub(1))
         } else {
            at.saturating_sub(1)
         }
      };
      if let Some(at) = self.actions {
         let at = moved(at, self.list_actions().len());
         self.actions = Some(at);
         self.first_action = follow(self.first_action, at, VISIBLE_ACTIONS);
         return self.draw();
      }
      if let Some(form) = &mut self.form {
         return form.step(down).map(drop);
      }
      if self.shape() == Some(Shape::Detail) {
         return Ok(());
      }
      if self.shape().is_none() && self.query.trim().is_empty() && !self.expanded {
         if down {
            self.expanded = true;
            return self.refresh(store);
         }
         return Ok(());
      }
      let old = self.selected;
      self.selected = moved(old, self.rows().count());
      let first = follow(self.first, self.selected, VISIBLE);
      if first != self.first {
         return self.draw();
      }
      for (index, selected) in [(old, false), (self.selected, true)] {
         let (Some(mark), Some(row)) = (
            index
               .checked_sub(self.first)
               .and_then(|at| self.marks.get(at)),
            self.row(index),
         ) else {
            continue;
         };
         let name = Label {
            clip: true,
            ..words(&row.label, 14, 450, bright(selected))
         };
         mark.frame.update_box(&row_style(selected))?;
         mark.name.update_label(&name)?;
      }
      let footer = self.draw_footer()?;
      self.footer.put(Some(footer));
      Ok(())
   }

   fn draw_header(&mut self) -> Result<(), UiError> {
      let searches = self.page().is_none_or(|page| page.shape() == Shape::List);
      let header = boxed(&BoxStyle {
         // The search box brings as much room of its own.
         gap: if searches { 0 } else { 12 },
         height: Some(HEADER),
         padding: (18, 0),
         ..LINE
      })?;
      self.search = None;
      self.frameless = None;
      if self.page().is_some() {
         let back = Node::create_box(BACK, &BoxStyle {
            align: Align::Center,
            justify: Justify::Center,
            fill: false,
            width: Some(26),
            min_width: Some(26),
            height: Some(26),
            background: some(RAISED),
            border: some(HAIRLINE),
            border_width: 1,
            radius: 7,
            hover: hovered(SOFT),
            pressable: true,
            ..BOX
         })?;
         back.insert(&glyph(Glyph::ChevronLeft, TEXT)?, None);
         header.insert(&back, None);
      } else {
         header.insert(&glyph(Glyph::Search, MUTED)?, None);
      }
      match self.page() {
         Some(page) if page.shape() != Shape::List => {
            header.insert(&chip(Some(&Picture::Glyph(page.glyph())), 22, TEXT)?, None);
            header.insert(&line(page.title(), 16, 500, BRIGHT)?, None);
         },
         page => {
            let placeholder = page.map_or("Search for commands...", Page::placeholder);
            let search = input(SEARCH, "", placeholder, false)?;
            let _ = search.focus_input();
            header.insert(&search, None);
            self.search = Some(search);
            self.frameless = element_rules(FRAMELESS).ok();
         },
      }
      self.header.put(Some(header));
      Ok(())
   }

   fn draw_row(&mut self, index: usize, row: &Row) -> Drawn {
      let selected = index == self.selected;
      let frame = Node::create_box(ROW + index as u32, &row_style(selected))?;
      frame.insert(&chip(Some(&row.icon), 26, bright(selected))?, None);
      let text = boxed(&BoxStyle { gap: 8, ..LINE })?;
      let name = line(&row.label, 14, 450, bright(selected))?;
      text.insert(&name, None);
      if let Some(detail) = &row.detail {
         text.insert(&line(detail, 12, 400, MUTED)?, None);
      }
      frame.insert(&text, None);
      let tail = boxed(&BoxStyle {
         gap: 8,
         fill: false,
         ..LINE
      })?;
      let kind = match &row.tail {
         Tail::None => None,
         Tail::Calculator => Some("Calculator"),
         Tail::Command(alias, hotkey) => {
            if let Some(alias) = alias {
               tail.insert(
                  &around(
                     &BoxStyle {
                        fill: false,
                        padding: (6, 2),
                        background: some(RAISED),
                        border: some(HAIRLINE),
                        border_width: 1,
                        radius: 5,
                        ..BOX
                     },
                     &[label(alias, 11, 400, MUTED)?],
                  )?,
                  None,
               );
            }
            if let Some(hotkey) = hotkey {
               tail.insert(&keys(hotkey, self.mac)?, None);
            }
            hotkey.is_none().then_some("Command")
         },
      };
      if let Some(kind) = kind {
         tail.insert(&label(kind, 12, 400, MUTED)?, None);
      }
      frame.insert(&tail, None);
      let shown = boxed(&BOX)?;
      shown.insert(&frame, None);
      self.marks.push(Mark { frame, name });
      Ok(shown)
   }

   /// The rows from the first that shows, and how tall they are.
   fn draw_rows(&mut self) -> Result<(Node, u32), UiError> {
      self.marks.clear();
      self.first = follow(self.first, self.selected, VISIBLE).min(self.selected);
      let list = boxed(&BoxStyle {
         padding: (8, 8),
         ..BOX
      })?;
      let sections = std::mem::take(&mut self.sections);
      let mut height = 16;
      let mut index = 0;
      let mut drawn = Ok(());
      'all: for section in &sections {
         let last = index + section.rows.len();
         if last <= self.first {
            index = last;
            continue;
         }
         if let Some(title) = section.title {
            let title = label(title, 11, 600, MUTED).and_then(|title| {
               around(
                  &BoxStyle {
                     padding: (10, 7),
                     ..BOX
                  },
                  &[title],
               )
            });
            match title {
               Ok(title) => list.insert(&title, None),
               Err(err) => drawn = Err(err),
            }
            height += TITLE_HEIGHT;
         }
         for row in &section.rows {
            if index >= self.first {
               match self.draw_row(index, row) {
                  Ok(row) => list.insert(&row, None),
                  Err(err) => drawn = Err(err),
               }
               height += ROW_HEIGHT;
            }
            index += 1;
            if drawn.is_err() || index >= self.first + MOST {
               break 'all;
            }
         }
      }
      self.sections = sections;
      drawn?;
      if index == 0 {
         let empty = around(
            &BoxStyle {
               align: Align::Center,
               padding: (0, 40),
               ..BOX
            },
            &[label("No results", 14, 400, MUTED)?],
         )?;
         list.insert(&empty, None);
         height += 100;
      }
      Ok((scrolled(&list, LIST)?, height.min(LIST)))
   }

   fn draw_actions(&self, chosen: usize) -> Drawn {
      let list = boxed(&BoxStyle {
         padding: (6, 0),
         ..BOX
      })?;
      for (index, action) in self
         .list_actions()
         .iter()
         .enumerate()
         .skip(self.first_action)
      {
         let selected = index == chosen;
         let row = Node::create_box(ACTION + index as u32, &action_style(selected))?;
         row.insert(&chip(action.icon.as_ref(), 22, TEXT)?, None);
         row.insert(&line(&action.label, 13, 450, bright(selected))?, None);
         list.insert(&row, None);
      }
      let panel = boxed(&BoxStyle {
         fill: false,
         width: Some(300),
         min_width: Some(300),
         padding: (0, 6),
         background: some(ELEVATED),
         border: some(HAIRLINE),
         border_width: 1,
         radius: 12,
         ..BOX
      })?;
      let title = around(
         &BoxStyle {
            padding: (14, 6),
            ..BOX
         },
         &[label("Actions", 11, 600, MUTED)?],
      )?;
      panel.insert(&title, None);
      panel.insert(&scrolled(&list, ACTIONS)?, None);
      panel.set_box_shadow(&[below(12, 40, "#00000080")])?;
      panel.set_layer(Some(Layer {
         top:    None,
         right:  Some(10),
         bottom: Some(10),
         left:   None,
         floats: false,
      }))?;
      Ok(panel)
   }

   fn draw_detail(&self) -> Drawn {
      let detail = boxed(&BoxStyle {
         gap: 16,
         padding: (22, 22),
         ..BOX
      })?;
      if let Some(Page::Sum {
         heading,
         expression,
         result,
      }) = self.page()
      {
         detail.insert(&label(heading, 30, 600, BRIGHT)?, None);
         let rows = boxed(&BOX)?;
         for (index, (name, value)) in [("Expression", expression), ("Result", result)]
            .into_iter()
            .enumerate()
         {
            if index > 0 {
               rows.insert(&rule()?, None);
            }
            rows.insert(
               &around(
                  &BoxStyle {
                     gap: 16,
                     justify: Justify::Between,
                     padding: (0, 9),
                     ..LINE
                  },
                  &[label(name, 13, 400, MUTED)?, label(value, 13, 500, BRIGHT)?],
               )?,
               None,
            );
         }
         detail.insert(&rows, None);
      }
      Ok(detail)
   }

   fn draw_footer(&self) -> Drawn {
      let hint = if self.recording.is_some() {
         "Press a key combo, Backspace to clear, Esc to cancel"
      } else {
         self.page().map_or("Equicord", Page::title)
      };
      let main = if self.recording.is_some() {
         None
      } else if let Some(form) = &self.form {
         Some(form.submit_label().to_owned())
      } else if let Some(page) = self.page().filter(|page| page.shape() == Shape::Detail) {
         page_actions(page)
            .into_iter()
            .next()
            .map(|action| action.label)
      } else {
         self
            .chosen()
            .and_then(|row| row.actions.first())
            .map(|action| action.label.clone())
      };
      let bar = boxed(&BoxStyle {
         gap: 12,
         justify: Justify::Between,
         height: Some(BAR - 1),
         padding: (14, 0),
         background: some(FOOTER),
         radius: 13,
         ..LINE
      })?;
      bar.insert(&line(hint, 12, 500, MUTED)?, None);
      let side = boxed(&BoxStyle {
         gap: 10,
         fill: false,
         ..LINE
      })?;
      let action = |name: &str, combo: &[&str]| {
         let combo = combo
            .iter()
            .map(|key| (*key).to_owned())
            .collect::<Vec<_>>();
         around(
            &BoxStyle {
               gap: 7,
               fill: false,
               ..LINE
            },
            &[label(name, 12, 500, TEXT)?, keys(&combo, self.mac)?],
         )
      };
      if let Some(main) = main {
         side.insert(&action(&main, &["enter"])?, None);
      }
      if self.recording.is_none() && !self.list_actions().is_empty() {
         side.insert(
            &boxed(&BoxStyle {
               fill: false,
               width: Some(1),
               height: Some(14),
               background: some(HAIRLINE),
               ..BOX
            })?,
            None,
         );
         side.insert(&action("Actions", &["ctrl", "k"])?, None);
      }
      bar.insert(&side, None);
      Ok(bar)
   }

   /// Draws everything under the search box.
   pub fn draw(&mut self) -> Result<(), UiError> {
      if self.page().is_none() && self.query.trim().is_empty() && !self.expanded {
         self.marks.clear();
         self.lower.put(None);
         return self.fill(HEADER);
      }
      let lower = boxed(&BOX)?;
      lower.insert(&rule()?, None);
      let height = if let Some(form) = &self.form {
         lower.insert(&form.body.place, None);
         HEIGHT
      } else {
         let (main, height) = if self.shape() == Some(Shape::Detail) {
            (self.draw_detail()?, 170)
         } else {
            self.draw_rows()?
         };
         // The Actions list opens upwards, over the search box without this.
         let room = self
            .actions
            .map(|_| self.list_actions().len() as u32 * ACTION_HEIGHT)
            .map(|rows| rows.min(ACTIONS) + ACTIONS_FRAME)
            .filter(|room| *room > height);
         let height = room.unwrap_or(height);
         let body = around(
            &BoxStyle {
               height: room,
               ..BOX
            },
            &[main],
         )?;
         if let Some(chosen) = self.actions {
            body.insert(&self.draw_actions(chosen)?, None);
         }
         lower.insert(&body, None);
         height
      };
      lower.insert(&rule()?, None);
      self.footer = Slot::new()?;
      lower.insert(&self.footer.place, None);
      let footer = self.draw_footer()?;
      self.footer.put(Some(footer));
      self.lower.put(Some(lower));
      self.fill(HEADER + BAR + height)
   }

   /// Keeps the palette's top in place while less than all of it shows. A
   /// press there is one beside the palette.
   fn fill(&mut self, taken: u32) -> Result<(), UiError> {
      let rest = HEIGHT.saturating_sub(taken);
      self.filler.put(if rest == 0 {
         None
      } else {
         Some(Node::create_box(OUTSIDE, &BoxStyle {
            height: Some(rest),
            pressable: true,
            ..BOX
         })?)
      });
      Ok(())
   }
}
