//! The Game Browser: every game Discord can detect, as cards to idle or star.

use std::cell::RefCell;

use sunbird_sdk::ToastKind;

use super::{
   App,
   GAMES,
   Options,
   ROTATION,
   Rotation,
   STATE,
   TAG_BROWSE,
   TAG_PAGE,
   favorites,
   is_idling,
   load_apps,
   notify,
   save_text,
   set_favorites,
   sunbird::plugin::{
      log::{
         Level,
         write,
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
         Select,
         SelectEntry,
         UiError,
         mount,
         open_wide_dialog,
      },
   },
};

const PAGE_SIZE: usize = 60;

const TAG_DIALOG: u32 = 20;
const TAG_SEARCH: u32 = 21;
const TAG_ALL: u32 = 22;
const TAG_FAVORITES: u32 = 23;
const TAG_GENRE: u32 = 24;
const TAG_MORE: u32 = 25;
const TAG_AGAIN: u32 = 26;
/// The card of the game [`number`]ed `n` has `TAG_CARD + n * 2` on its button
/// and the tag after that on its star.
const TAG_CARD: u32 = 100;

const COVER: (u32, u32) = (144, 192);
const STAR: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" d="m12 2.8 2.8 5.8 6.3.9-4.6 4.4 1.1 6.3L12 17.2l-5.6 3 1.1-6.3-4.6-4.4 6.3-.9L12 2.8Z"/></svg>"#;
const STAR_ON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#f0b232" d="m12 1.4 3.2 6.5 7.2 1-5.2 5.1 1.2 7.2L12 17.8l-6.4 3.4 1.2-7.2-5.2-5.1 7.2-1L12 1.4Z"/></svg>"##;

const COLUMN: BoxStyle = BoxStyle {
   row:          false,
   gap:          8,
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
};

const ROW: BoxStyle = BoxStyle {
   row: true,
   align: Align::Center,
   ..COLUMN
};

pub struct Browser {
   _mounted:  Mounted,
   subtitle:  Node,
   tabs:      [Node; 2],
   /// Holds the genres, which come with the games.
   genres:    Node,
   genre_box: Option<Node>,
   results:   Node,
   shown:     Option<Node>,
   query:     String,
   genre:     String,
   starred:   bool,
   limit:     usize,
   failed:    bool,
}

thread_local! {
   /// The id of every game that had a card, by its number. A number never moves
   /// to another game, so a press still waiting when the cards change can't land
   /// on the next one.
   static NUMBERS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn number(id: &str) -> u32 {
   let at = NUMBERS.with_borrow_mut(|known| {
      known.iter().position(|one| one == id).unwrap_or_else(|| {
         known.push(id.to_owned());
         known.len() - 1
      })
   });
   u32::try_from(at).unwrap_or(u32::MAX)
}

fn boxed(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(TAG_PAGE, style)
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Label {
   Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: true,
   }
}

fn words(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(TAG_PAGE, &label(text, size, weight, color))
}

fn button_of(label: &str, style: ButtonStyle) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      // A danger button is solid while active.
      active: style == ButtonStyle::Danger,
      style,
      disabled: false,
   })
}

fn button(tag: u32, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(tag, &button_of(label, style))
}

/// `n` with a comma between thousands.
fn grouped(n: usize) -> String {
   let digits = n.to_string();
   let mut out = String::new();
   for (index, digit) in digits.chars().enumerate() {
      if index > 0 && (digits.len() - index).is_multiple_of(3) {
         out.push(',');
      }
      out.push(digit);
   }
   out
}

/// A button that opens the browser, and where its names come from.
pub fn about(key: &str) -> Result<(Node, Mounted), UiError> {
   let root = boxed(&COLUMN)?;
   let line = boxed(&ROW)?;
   line.insert(
      &button(TAG_BROWSE, "Open Game Browser", ButtonStyle::Primary)?,
      None,
   );
   root.insert(&line, None);
   root.insert(
      &Node::create_markup(
         TAG_PAGE,
         "Game names must match an entry in [Discord's detectable games \
          list](https://discord.com/api/v9/applications/detectable). Press Ctrl+F on that page to \
          search it.",
      )?,
      None,
   );
   let mounted = mount(&format!("settings-page:{key}"), &root)?;
   Ok((root, mounted))
}

fn matches(app: &App, query: &str) -> bool {
   query.is_empty()
      || app.name.to_lowercase().contains(query)
      || app
         .aliases
         .iter()
         .any(|alias| alias.to_lowercase().contains(query))
}

fn cover(app: &App) -> Result<Node, UiError> {
   let picture = |hash: &str, size: u32, (width, height): (u32, u32)| {
      Node::create(
         TAG_PAGE,
         &Component::Image(Image {
            url: format!(
               "https://cdn.discordapp.com/app-icons/{}/{hash}.webp?size={size}",
               app.id
            ),
            width,
            height,
         }),
      )
   };
   if let Some(hash) = &app.cover {
      return picture(hash, 300, COVER);
   }
   let blank = boxed(&BoxStyle {
      align: Align::Center,
      justify: Justify::Center,
      width: Some(COVER.0),
      height: Some(COVER.1),
      fill: false,
      background: Some("background-mod-strong".to_owned()),
      radius: 6,
      ..COLUMN
   })?;
   let inside = match &app.icon {
      Some(hash) => picture(hash, 128, (64, 64))?,
      None => {
         Node::create(
            TAG_PAGE,
            &Component::Icon(Icon::Mana("GameController".to_owned())),
         )?
      },
   };
   blank.insert(&inside, None);
   Ok(blank)
}

fn card(app: &App, idling: bool, starred: bool) -> Result<Node, UiError> {
   let tag = TAG_CARD.saturating_add(number(&app.id).saturating_mul(2));
   let card = boxed(&BoxStyle {
      gap: 4,
      fill: false,
      width: Some(COVER.0 + 18),
      padding: (8, 8),
      background: Some("background-mod-subtle".to_owned()),
      border: Some(
         if idling {
            "status-positive"
         } else {
            "#00000000"
         }
         .to_owned(),
      ),
      border_width: 1,
      radius: 8,
      hover: Some(BoxHover {
         background: Some("background-mod-normal".to_owned()),
         border:     None,
         opacity:    1.0,
      }),
      ..COLUMN
   })?;
   card.insert(&cover(app)?, None);
   let line = boxed(&BoxStyle {
      gap: 4,
      justify: Justify::Between,
      ..ROW
   })?;
   let name = boxed(&BoxStyle {
      gap: 0,
      fill: false,
      width: Some(COVER.0 - 32),
      ..COLUMN
   })?;
   name.insert(&words(&app.name, 14, 600, "text-default")?, None);
   let genres = app
      .themes
      .iter()
      .take(2)
      .map(String::as_str)
      .collect::<Vec<_>>()
      .join(" · ");
   let genres = if genres.is_empty() { " " } else { &genres };
   name.insert(&words(genres, 12, 400, "text-muted")?, None);
   line.insert(&name, None);
   line.insert(
      &Node::create(
         tag.saturating_add(1),
         &Component::Button(Button {
            label:    if starred {
               "Remove from favorites"
            } else {
               "Add to favorites"
            }
            .to_owned(),
            icon:     Some(Icon::Svg(if starred { STAR_ON } else { STAR }.to_owned())),
            style:    ButtonStyle::Icon,
            active:   false,
            disabled: false,
         }),
      )?,
      None,
   );
   card.insert(&line, None);
   card.insert(
      &if idling {
         button(tag, "Stop", ButtonStyle::Danger)?
      } else {
         button(tag, "Idle", ButtonStyle::Primary)?
      },
      None,
   );
   Ok(card)
}

fn tab_labels(starred: usize) -> [String; 2] {
   [
      "All Games".to_owned(),
      if starred == 0 {
         "Favorites".to_owned()
      } else {
         format!("Favorites ({starred})")
      },
   ]
}

const fn tab_style(on: bool) -> ButtonStyle {
   if on {
      ButtonStyle::Primary
   } else {
      ButtonStyle::Secondary
   }
}

/// Every genre there is, by name.
fn genre_select(apps: &[App], picked: &str) -> Select {
   let mut genres = apps
      .iter()
      .flat_map(|app| app.themes.iter().map(String::as_str))
      .collect::<Vec<_>>();
   genres.sort_unstable();
   genres.dedup();
   let entry = |value: &str, label: &str| {
      SelectEntry {
         value: value.to_owned(),
         label: label.to_owned(),
      }
   };
   Select {
      entries:  std::iter::once(entry("", "All genres"))
         .chain(genres.into_iter().map(|genre| entry(genre, genre)))
         .collect(),
      selected: Some(picked.to_owned()),
   }
}

impl Browser {
   /// The games to show, the idling ones first, and how many there are.
   fn pick(&self, apps: &[App], order: &[usize], games: &str, starred: &[String]) -> (Vec<App>, usize) {
      let query = self.query.trim().to_lowercase();
      let mut pinned = Vec::new();
      let mut found = Vec::new();
      for app in order.iter().filter_map(|index| apps.get(*index)) {
         if is_idling(app, games) {
            pinned.push(app);
         } else if (!self.starred || starred.contains(&app.id))
            && (self.genre.is_empty() || app.themes.contains(&self.genre))
            && matches(app, &query)
         {
            found.push(app);
         }
      }
      if !query.is_empty() {
         found.sort_by_key(|app| !app.name.to_lowercase().starts_with(&query));
      }
      let count = pinned.len() + found.len();
      let shown = pinned
         .into_iter()
         .chain(found)
         .take(self.limit)
         .cloned()
         .collect();
      (shown, count)
   }

   fn draw(&mut self, apps: Option<&[App]>, order: &[usize]) -> Result<(), UiError> {
      let games = Options::load().games;
      let mut starred = favorites();
      if let Some(apps) = apps {
         starred.retain(|id| apps.iter().any(|app| app.id == *id));
      }
      let labels = tab_labels(starred.len());
      for ((tab, label), on) in self
         .tabs
         .iter()
         .zip(&labels)
         .zip([!self.starred, self.starred])
      {
         tab.update(&button_of(label, tab_style(on)))?;
      }
      if self.genre_box.is_none()
         && let Some(apps) = apps
      {
         let select = Node::create_select(TAG_GENRE, &genre_select(apps, &self.genre))?;
         self.genres.insert(&select, None);
         self.genre_box = Some(select);
      }
      let (shown, count) = self.pick(apps.unwrap_or_default(), order, &games, &starred);
      let subtitle = match (apps, count) {
         (None, _) => String::new(),
         (_, 1) => "1 game".to_owned(),
         (_, count) => format!("{} games", grouped(count)),
      };
      self
         .subtitle
         .update_label(&label(&subtitle, 14, 400, "text-subtle"))?;
      let body = boxed(&COLUMN)?;
      if shown.is_empty() {
         let empty = boxed(&BoxStyle {
            align: Align::Center,
            padding: (0, 48),
            gap: 12,
            ..COLUMN
         })?;
         let text = if self.failed {
            "Couldn't load Discord's game list."
         } else if apps.is_none() {
            "Loading games..."
         } else if self.starred && starred.is_empty() {
            "No favorites yet. Click the star on a game to add it here."
         } else {
            "No games match your search."
         };
         empty.insert(&words(text, 16, 400, "text-muted")?, None);
         if self.failed {
            empty.insert(
               &button(TAG_AGAIN, "Try again", ButtonStyle::Secondary)?,
               None,
            );
         }
         body.insert(&empty, None);
      } else {
         let grid = boxed(&BoxStyle {
            gap: 12,
            align: Align::Start,
            wrap: true,
            ..ROW
         })?;
         for app in &shown {
            let card = card(
               app,
               is_idling(app, &games),
               starred.contains(&app.id),
            )?;
            grid.insert(&card, None);
         }
         body.insert(&grid, None);
         if shown.len() < count {
            let line = boxed(&BoxStyle {
               justify: Justify::Center,
               ..ROW
            })?;
            line.insert(
               &button(TAG_MORE, "Show more", ButtonStyle::Secondary)?,
               None,
            );
            body.insert(&line, None);
         }
      }
      if let Some(old) = self.shown.take() {
         self.results.remove(&old);
      }
      self.results.insert(&body, None);
      self.shown = Some(body);
      Ok(())
   }
}

pub fn refresh() {
   STATE.with_borrow_mut(|state| {
      let Some(browser) = state.browser.as_mut() else {
         return;
      };
      if let Err(err) = browser.draw(state.apps.as_deref(), &state.order) {
         write(Level::Warn, &format!("the games: {}", err.name()));
      }
   });
}

fn build() -> Result<Browser, UiError> {
   let root = Node::create_box(TAG_DIALOG, &BoxStyle { gap: 16, ..COLUMN })?;
   // The root's first child is drawn in the title's place, edge to edge.
   let head = boxed(&BoxStyle {
      gap: 4,
      padding: (24, 0),
      ..COLUMN
   })?;
   head.insert(&words("Game Browser", 20, 600, "text-strong")?, None);
   let subtitle = words("", 14, 400, "text-subtle")?;
   head.insert(&subtitle, None);
   root.insert(&head, None);
   let toolbar = boxed(&BoxStyle { wrap: true, ..ROW })?;
   let holder = |gap: u32, width: Option<u32>| {
      boxed(&BoxStyle {
         gap,
         fill: false,
         width,
         ..ROW
      })
   };
   let row = holder(6, None)?;
   let [all, starred] = tab_labels(0);
   let tabs = [
      button(TAG_ALL, &all, tab_style(true))?,
      button(TAG_FAVORITES, &starred, tab_style(false))?,
   ];
   for tab in &tabs {
      row.insert(tab, None);
   }
   toolbar.insert(&row, None);
   let search = boxed(&BoxStyle {
      fill: false,
      width: Some(320),
      ..COLUMN
   })?;
   let input = Node::create(
      TAG_SEARCH,
      &Component::Input(Input {
         initial:     String::new(),
         placeholder: "Search games".to_owned(),
         style:       InputStyle::Plain,
         multiline:   false,
      }),
   )?;
   search.insert(&input, None);
   toolbar.insert(&search, None);
   let genres = boxed(&BoxStyle {
      fill: false,
      width: Some(200),
      ..COLUMN
   })?;
   toolbar.insert(&genres, None);
   root.insert(&toolbar, None);
   let results = boxed(&COLUMN)?;
   root.insert(&results, None);
   let mounted = open_wide_dialog(
      &Dialog {
         title:    String::new(),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      None,
   )?;
   let _ = input.focus_input();
   Ok(Browser {
      _mounted: mounted,
      subtitle,
      tabs,
      genres,
      genre_box: None,
      results,
      shown: None,
      query: String::new(),
      genre: String::new(),
      starred: false,
      limit: PAGE_SIZE,
      failed: false,
   })
}

async fn load() {
   set(|browser| browser.failed = false);
   refresh();
   if STATE.with_borrow(|state| state.apps.is_some()) {
      return;
   }
   if let Err(err) = load_apps().await {
      write(Level::Warn, &err);
      set(|browser| browser.failed = true);
   }
   refresh();
}

pub async fn open() {
   let old = STATE.with_borrow_mut(|state| state.browser.take());
   drop(old);
   match build() {
      Ok(browser) => STATE.with_borrow_mut(|state| state.browser = Some(browser)),
      Err(err) => {
         write(
            Level::Error,
            &format!("opening the Game Browser: {}", err.name()),
         );
         return;
      },
   }
   load().await;
}

fn set(act: impl FnOnce(&mut Browser)) {
   STATE.with_borrow_mut(|state| {
      if let Some(browser) = state.browser.as_mut() {
         act(browser);
      }
   });
}

/// Changes what is looked for, and shows the first of it.
fn look(act: impl FnOnce(&mut Browser)) {
   set(|browser| {
      act(browser);
      browser.limit = PAGE_SIZE;
   });
   refresh();
}

fn idle(app: &App) {
   save_text(GAMES, app.id.clone());
}

/// Stopping a game while rotation runs would only last until the next switch,
/// so it turns rotation off too.
fn stop(app: &App) {
   let options = Options::load();
   if options.rotation != Rotation::Off {
      save_text(ROTATION, "off".to_owned());
      notify("Stopped, and rotation is now off.", ToastKind::Message);
   }
   let left = options
      .games
      .split(',')
      .map(str::trim)
      .filter(|entry| {
         !entry.is_empty()
            && *entry != app.id
            && entry.to_lowercase() != app.name.to_lowercase()
      })
      .collect::<Vec<_>>()
      .join(", ");
   save_text(GAMES, left);
}

fn toggle_star(app: &App) {
   let mut starred = favorites();
   match starred.iter().position(|id| *id == app.id) {
      Some(at) => {
         starred.remove(at);
      },
      None => starred.push(app.id.clone()),
   }
   set_favorites(&starred);
}

pub fn dismissed() {
   let old = STATE.with_borrow_mut(|state| state.browser.take());
   drop(old);
}

pub const fn is_root(tag: u32) -> bool {
   tag == TAG_DIALOG
}

pub fn typed(tag: u32, value: String) {
   match tag {
      TAG_SEARCH => look(|browser| browser.query = value),
      TAG_GENRE => {
         look(|browser| browser.genre = value);
      },
      _ => {},
   }
}

pub async fn pressed(tag: u32) {
   match tag {
      TAG_ALL => look(|browser| browser.starred = false),
      TAG_FAVORITES => look(|browser| browser.starred = true),
      TAG_MORE => {
         set(|browser| browser.limit += PAGE_SIZE);
         refresh();
      },
      TAG_AGAIN => load().await,
      TAG_CARD.. => {
         let index = ((tag - TAG_CARD) / 2) as usize;
         let app = NUMBERS.with_borrow(|known| known.get(index).cloned()).and_then(|id| {
            STATE.with_borrow(|state| state.apps.as_ref()?.iter().find(|app| app.id == id).cloned())
         });
         let Some(app) = app else {
            return;
         };
         if (tag - TAG_CARD) % 2 == 1 {
            toggle_star(&app);
         } else if is_idling(&app, &Options::load().games) {
            stop(&app);
         } else {
            idle(&app);
         }
         refresh();
      },
      _ => {},
   }
}
