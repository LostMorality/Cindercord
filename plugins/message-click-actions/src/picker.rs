//! The boxes on the settings page that show the emojis to react with, and the
//! window a press on one opens to pick another.
//!
//! The original opens Discord's own reaction picker there, which this client
//! only opens for a message.

use std::cell::RefCell;

use crate::{
   exports::sunbird::plugin::ui_handler::Event,
   sunbird::{
      plugin::{
         log::{
            Level,
            write,
         },
         settings::{
            self,
            Value as Setting,
         },
         stores::{
            Cell,
            sql,
         },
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
            UiError,
            mount,
            open_wide_dialog,
         },
      },
   },
   Options,
   options::{
      EXTRA,
      MAX_EXTRA,
      MORE_BOX,
      REACT,
      REACT_BOX,
      normalize,
   },
};

const INERT: u32 = 40;
const REACT_TRIGGER: u32 = 41;
const MORE_TRIGGER: u32 = 42;
const DIALOG: u32 = 43;
const SEARCH: u32 = 44;
const MORE: u32 = 45;
/// The emoji at place `n` of all there are has the tag `EMOJI + n`.
const EMOJI: u32 = 1000;

/// The picture of a custom emoji in its box, and the side it is asked for at.
const PICTURE: u32 = 34;
const ASKED: u32 = 48;
/// Emojis drawn at once, a few screens full.
const PAGE: usize = 180;
/// Discord's emoji in the order of its picker, each with its names.
const TABLE: &str = include_str!("emojis.txt");

const PLAIN: BoxStyle = BoxStyle {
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
};

#[derive(Clone, PartialEq, Eq)]
struct Choice {
   /// As the settings keep it: `name:id`, or the emoji.
   value:    String,
   /// What the search looks in.
   names:    String,
   animated: bool,
}

/// Which setting the window picks for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum For {
   React,
   More,
}

struct Open {
   _mounted: Mounted,
   results:  Node,
   shown:    Option<Node>,
   whose:    For,
   query:    String,
   limit:    usize,
}

#[derive(Default)]
struct State {
   boxes:   Vec<(Node, Mounted)>,
   choices: Vec<Choice>,
   open:    Option<Open>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(INERT, &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: true,
   })
}

/// The id of a custom emoji written `name:id`.
fn custom(emoji: &str) -> Option<&str> {
   emoji
      .rsplit_once(':')
      .map(|(_, id)| id)
      .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
}

/// `emoji` as its box shows it.
fn preview(emoji: &str, animated: bool, size: u32) -> Result<Node, UiError> {
   match custom(emoji) {
      Some(id) => {
         let moves = if animated { "&animated=true" } else { "" };
         Node::create(
            INERT,
            &Component::Image(Image {
               url:    format!(
                  "https://cdn.discordapp.com/emojis/{id}.webp?size={ASKED}{moves}"
               ),
               width:  PICTURE,
               height: PICTURE,
            }),
         )
      },
      None => label(emoji, size, 400, "text-default"),
   }
}

/// The box that opens the window, with `emoji` or "Pick Emoji" in it.
fn trigger(tag: u32, emoji: Option<(&str, bool)>) -> Result<Node, UiError> {
   let trigger = Node::create_box(tag, &BoxStyle {
      row: true,
      fill: false,
      align: Align::Center,
      justify: Justify::Center,
      min_width: Some(46),
      height: Some(46),
      padding: (8, 0),
      background: Some("background-secondary-alt".to_owned()),
      border: Some("input-border".to_owned()),
      border_width: 1,
      radius: 8,
      pressable: true,
      ..PLAIN
   })?;
   let inside = match emoji {
      Some((emoji, animated)) => preview(emoji, animated, 28)?,
      None => label("Pick Emoji", 16, 400, "text-default")?,
   };
   trigger.insert(&inside, None);
   Ok(trigger)
}

/// A heading with `trigger` under it, in place of the notice `place`.
fn put(place: &str, title: Option<&str>, trigger: &Node) -> Result<(Node, Mounted), UiError> {
   let column = Node::create_box(INERT, &BoxStyle {
      gap: 8,
      ..PLAIN
   })?;
   if let Some(title) = title {
      column.insert(&label(title, 16, 500, "text-strong")?, None);
   }
   // A row, so the box is no wider than what is in it.
   let row = Node::create_box(INERT, &BoxStyle {
      row: true,
      ..PLAIN
   })?;
   row.insert(trigger, None);
   column.insert(&row, None);
   let mounted = mount(&format!("settings-page:{place}"), &column)?;
   Ok((column, mounted))
}

/// Draws the boxes as `options` have the emojis, `false` where that can't be.
pub fn show_boxes(options: &Options) -> bool {
   let animated = options.react_emoji.trim().starts_with("<a:");
   let chosen = normalize(&options.react_emoji);
   let drawn = || {
      let react = trigger(
         REACT_TRIGGER,
         chosen.as_deref().map(|emoji| (emoji, animated)),
      )?;
      let mut boxes = vec![put(REACT_BOX, Some("Select Emoji For Reactions"), &react)?];
      if options.add_additional_reacts {
         boxes.push(put(MORE_BOX, None, &trigger(MORE_TRIGGER, None)?)?);
      }
      Ok::<_, UiError>(boxes)
   };
   // The old ones go first, since a place holds one tree at a time.
   STATE.with_borrow_mut(|state| std::mem::take(&mut state.boxes));
   match drawn() {
      Ok(boxes) => {
         STATE.with_borrow_mut(|state| state.boxes = boxes);
         true
      },
      Err(err) => {
         write(Level::Info, &format!("no emoji boxes: {}", err.name()));
         false
      },
   }
}

/// The emojis of the account's servers.
async fn server_emojis() -> Vec<Choice> {
   let query = "SELECT CAST(json_extract(e.value, '$.id') AS TEXT), json_extract(e.value, \
                '$.name'), json_extract(e.value, '$.animated') FROM guild_emojis, \
                json_each(CAST(guild_emojis.v AS TEXT)) AS e";
   // Older builds keep a server's emojis in its own row.
   let old = "SELECT CAST(json_extract(e.value, '$.id') AS TEXT), json_extract(e.value, \
              '$.name'), json_extract(e.value, '$.animated') FROM guilds, \
              json_each(json_extract(CAST(guilds.v AS TEXT), '$.emojis')) AS e";
   let found = match sql(query.to_owned(), Vec::new()).await {
      Ok(found) => Ok(found),
      Err(_) => sql(old.to_owned(), Vec::new()).await,
   };
   let rows = match found {
      Ok(found) => found.rows,
      Err(err) => {
         write(Level::Warn, &format!("reading server emojis: {err}"));
         return Vec::new();
      },
   };
   rows
      .into_iter()
      .filter_map(|row| {
         let mut cells = row.into_iter();
         let (Some(Cell::Text(id)), Some(Cell::Text(name))) = (cells.next(), cells.next()) else {
            return None;
         };
         Some(Choice {
            value:    format!("{name}:{id}"),
            names:    name.to_lowercase(),
            animated: matches!(cells.next(), Some(Cell::Integer(1))),
         })
      })
      .collect()
}

fn unicode() -> impl Iterator<Item = Choice> {
   TABLE.lines().filter_map(|line| {
      let (emoji, names) = line.split_once(' ')?;
      Some(Choice {
         value:    emoji.to_owned(),
         names:    names.to_lowercase(),
         animated: false,
      })
   })
}

/// The places of the emojis `query` finds, those it starts the name of first.
fn search(choices: &[Choice], query: &str) -> Vec<usize> {
   let query = query.trim().trim_matches(':').to_lowercase().replace(' ', "_");
   let mut found = choices
      .iter()
      .enumerate()
      .filter(|(_, choice)| choice.names.contains(&query))
      .map(|(at, _)| at)
      .collect::<Vec<_>>();
   if !query.is_empty() {
      found.sort_by_key(|&at| {
         !choices[at]
            .names
            .split(' ')
            .any(|name| name.starts_with(&query))
      });
   }
   found
}

fn grid(choices: &[Choice], query: &str, limit: usize) -> Result<Node, UiError> {
   let body = Node::create_box(INERT, &BoxStyle {
      gap: 12,
      ..PLAIN
   })?;
   let found = search(choices, query);
   if found.is_empty() {
      body.insert(
         &label("No emojis match your search", 16, 400, "text-muted")?,
         None,
      );
      return Ok(body);
   }
   let grid = Node::create_box(INERT, &BoxStyle {
      row: true,
      gap: 4,
      align: Align::Start,
      wrap: true,
      ..PLAIN
   })?;
   for &at in found.iter().take(limit) {
      let choice = &choices[at];
      let tag = EMOJI.saturating_add(u32::try_from(at).unwrap_or(u32::MAX));
      let cell = Node::create_box(tag, &BoxStyle {
         row: true,
         fill: false,
         align: Align::Center,
         justify: Justify::Center,
         width: Some(44),
         height: Some(44),
         radius: 4,
         hover: Some(BoxHover {
            background: Some("background-mod-normal".to_owned()),
            border:     None,
            opacity:    1.0,
         }),
         pressable: true,
         ..PLAIN
      })?;
      cell.insert(&preview(&choice.value, choice.animated, 28)?, None);
      grid.insert(&cell, None);
   }
   body.insert(&grid, None);
   if found.len() > limit {
      let more = Component::Button(Button {
         label:    "Show more".to_owned(),
         icon:     None,
         style:    ButtonStyle::Secondary,
         active:   false,
         disabled: false,
      });
      let line = Node::create_box(INERT, &BoxStyle {
         row: true,
         justify: Justify::Center,
         ..PLAIN
      })?;
      line.insert(&Node::create(MORE, &more)?, None);
      body.insert(&line, None);
   }
   Ok(body)
}

fn redraw() {
   let drawn = STATE.with_borrow_mut(|state| {
      let Some(open) = &mut state.open else {
         return Ok(());
      };
      let new = grid(&state.choices, &open.query, open.limit)?;
      if let Some(old) = open.shown.take() {
         open.results.remove(&old);
      }
      open.results.insert(&new, None);
      open.shown = Some(new);
      Ok::<_, UiError>(())
   });
   if let Err(err) = drawn {
      write(Level::Warn, &format!("the emojis weren't drawn: {}", err.name()));
   }
}

fn build(whose: For) -> Result<Open, UiError> {
   let root = Node::create_box(DIALOG, &BoxStyle {
      gap: 16,
      ..PLAIN
   })?;
   // The first child stands in the title's place.
   root.insert(&label("Pick Emoji", 20, 600, "text-strong")?, None);
   let input = Node::create(
      SEARCH,
      &Component::Input(Input {
         initial:     String::new(),
         placeholder: "Find the perfect emoji".to_owned(),
         style:       InputStyle::Plain,
         multiline:   false,
      }),
   )?;
   root.insert(&input, None);
   let results = Node::create_box(INERT, &PLAIN)?;
   root.insert(&results, None);
   let mounted = open_wide_dialog(
      &Dialog {
         title:    String::new(),
         subtitle: None,
         size:     DialogSize::Medium,
      },
      &root,
      None,
   )?;
   let _ = input.focus_input();
   Ok(Open {
      _mounted: mounted,
      results,
      shown: None,
      whose,
      query: String::new(),
      limit: PAGE,
   })
}

async fn open(whose: For) {
   let mut choices = server_emojis().await;
   choices.extend(unicode());
   let old = STATE.with_borrow_mut(|state| state.open.take());
   drop(old);
   match build(whose) {
      Ok(open) => {
         STATE.with_borrow_mut(|state| {
            state.choices = choices;
            state.open = Some(open);
         });
         redraw();
      },
      Err(err) => write(Level::Warn, &format!("no window to pick in: {}", err.name())),
   }
}

/// `list` with `emoji` in it, unless it has that or enough others.
fn with_emoji(list: &str, emoji: &str) -> String {
   let mut all = Vec::new();
   for one in list.split(['\n', ',']).map(str::trim).chain([emoji]) {
      if !one.is_empty() && !all.contains(&one) {
         all.push(one);
      }
   }
   all.truncate(MAX_EXTRA);
   all.join(", ")
}

fn picked(at: usize) {
   let done = STATE.with_borrow_mut(|state| {
      let choice = state.choices.get(at)?.clone();
      Some((state.open.take()?, choice))
   });
   let Some((open, choice)) = done else {
      return;
   };
   let whose = open.whose;
   drop(open);
   let (key, value) = match whose {
      For::React if choice.animated => (REACT, format!("<a:{}>", choice.value)),
      For::React => (REACT, choice.value),
      For::More => {
         let list = Options::load().additional_react_emojis;
         (EXTRA, with_emoji(&list, &choice.value))
      },
   };
   if !settings::set(key, &Setting::Text(value)) {
      write(Level::Warn, "the emoji wasn't saved");
   }
}

/// Takes an event of the boxes or the window, `false` for any other.
pub async fn event(tag: u32, event: &Event) -> bool {
   match (tag, event) {
      (REACT_TRIGGER, Event::Press) => open(For::React).await,
      (MORE_TRIGGER, Event::Press) => open(For::More).await,
      (DIALOG, Event::Dismissed) => {
         let old = STATE.with_borrow_mut(|state| state.open.take());
         drop(old);
      },
      (SEARCH, Event::Input(query)) => {
         STATE.with_borrow_mut(|state| {
            if let Some(open) = &mut state.open {
               open.query.clone_from(query);
               open.limit = PAGE;
            }
         });
         redraw();
      },
      (MORE, Event::Press) => {
         STATE.with_borrow_mut(|state| {
            if let Some(open) = &mut state.open {
               open.limit += PAGE;
            }
         });
         redraw();
      },
      (tag, Event::Press) if tag >= EMOJI => picked((tag - EMOJI) as usize),
      _ => return (INERT..=MORE).contains(&tag),
   }
   true
}
