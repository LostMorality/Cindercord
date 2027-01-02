//! The settings page, laid out as the original lays out its tab.

use std::collections::HashSet;

use crate::{
   people::{
      Collection,
      DM,
      Person,
   },
   sunbird::plugin::{
      host::local_offset,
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
         UiError,
         open_page,
      },
   },
};

pub const TITLE: &str = "I Remember You";
const ABOUT: &str = "Provides a list of users you have mentioned or replied to, or those who own \
                     the servers you belong to (owner*), or are members of your guild";
const EMPTY: &str = "It's empty right now";
/// People drawn at first and for each press on Load More.
pub const AT_ONCE: usize = 200;

pub const PAGE: u32 = 1;
pub const SEARCH: u32 = 2;
pub const MORE: u32 = 3;
const PLAIN: u32 = 4;
/// From here on, a tag is one of [`Act`]'s on the page's `ids`.
const ACTS: u32 = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Act {
   Profile,
   CopyUser,
   CopyServer,
}

const KINDS: [Act; 3] = [Act::Profile, Act::CopyUser, Act::CopyServer];

const COLUMN: BoxStyle = BoxStyle {
   row:          false,
   gap:          0,
   align:        Align::Stretch,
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
const ROW: BoxStyle = BoxStyle {
   row: true,
   align: Align::Center,
   ..COLUMN
};

fn plain(style: BoxStyle) -> Result<Node, UiError> {
   Node::create_box(PLAIN, &style)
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

/// Who `person` is and the day they were last updated, as the original words it.
fn tip(person: &Person) -> String {
   let day = person.updated.map_or_else(
      || "null".to_owned(),
      |at| {
         let offset = local_offset(at).unwrap_or(0);
         date(at.saturating_add_signed(i64::from(offset) * 1000) / 86_400_000)
      },
   );
   format!("{}, updated at {day}", person.username)
}

/// The day `days` after 1970 began, like 12/27/2026.
fn date(days: u64) -> String {
   // Years begin in March here, so a leap day is the last one.
   let from = days + 719_468;
   let (era, rest) = (from / 146_097, from % 146_097);
   let year = (rest - rest / 1460 + rest / 36_524 - rest / 146_096) / 365;
   let rest = rest - (365 * year + year / 4 - year / 100);
   let month = (5 * rest + 2) / 153;
   let day = rest - (153 * month + 2) / 5 + 1;
   let year = era * 400 + year + u64::from(month >= 10);
   format!("{}/{day}/{year}", (month + 2) % 12 + 1)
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

/// An id that is dim until the pointer is on it.
fn id_box(tag: u32, text: &str, size: u32, color: &str) -> Result<Node, UiError> {
   let node = Node::create_box(tag, &BoxStyle {
      opacity: 0.75,
      hover: Some(BoxHover {
         background: None,
         border:     None,
         opacity:    1.0,
      }),
      pressable: true,
      ..COLUMN
   })?;
   node.insert(&label(text, size, 400, color)?, None);
   Ok(node)
}

pub struct View {
   _mounted: Mounted,
   found:    Node,
   rows:     Node,
   /// What is in `found` and in `rows`.
   drawn:    Vec<Node>,
   listed:   Vec<Node>,
   query:    String,
   shown:    usize,
   /// Those Discord has loaded, whose ids have a menu.
   known:    HashSet<u64>,
   /// The ids the tags of the search's results and of the list stand for.
   ids:      Vec<u64>,
   /// How many of `ids` are the list's, which come first.
   own:      usize,
}

impl View {
   pub fn open(people: &Collection, known: HashSet<u64>) -> Result<Self, UiError> {
      let root = Node::create_box(PAGE, &BoxStyle {
         gap: 5,
         fill: true,
         ..COLUMN
      })?;
      let card = plain(BoxStyle {
         gap: 10,
         fill: true,
         padding: (16, 16),
         background: Some("card-background-default".to_owned()),
         border: Some("border-subtle".to_owned()),
         border_width: 1,
         radius: 8,
         ..COLUMN
      })?;
      card.insert(&label(ABOUT, 14, 400, "text-default")?, None);
      card.insert(
         &Node::create(
            SEARCH,
            &Component::Input(Input {
               initial:     String::new(),
               placeholder: "Filter by tag, username".to_owned(),
               style:       InputStyle::Plain,
               multiline:   false,
            }),
         )?,
         None,
      );
      let found = plain(BoxStyle {
         fill: true,
         ..COLUMN
      })?;
      card.insert(&found, None);
      root.insert(&card, None);
      let rows = plain(BoxStyle {
         gap: 5,
         fill: true,
         ..COLUMN
      })?;
      root.insert(&rows, None);
      let mut view = Self {
         _mounted: open_page(TITLE, &root)?,
         found,
         rows,
         drawn: Vec::new(),
         listed: Vec::new(),
         query: String::new(),
         shown: AT_ONCE,
         known,
         ids: Vec::new(),
         own: 0,
      };
      view.list(people)?;
      Ok(view)
   }

   /// What the tag `tag` does and the id it does it on.
   pub fn act(&self, tag: u32) -> Option<(Act, u64)> {
      let tag = usize::try_from(tag.checked_sub(ACTS)?).ok()?;
      Some((KINDS[tag % KINDS.len()], *self.ids.get(tag / KINDS.len())?))
   }

   fn tag(&self, act: Act) -> u32 {
      let at = self.ids.len().saturating_sub(1) * KINDS.len() + act as usize;
      u32::try_from(at).map_or(PLAIN, |at| ACTS.saturating_add(at))
   }

   pub fn search(&mut self, query: String, people: &Collection) -> Result<(), UiError> {
      self.query = query;
      self.results(people)
   }

   pub fn more(&mut self, people: &Collection) -> Result<(), UiError> {
      self.shown += AT_ONCE;
      self.list(people)
   }

   fn results(&mut self, people: &Collection) -> Result<(), UiError> {
      for node in self.drawn.drain(..) {
         self.found.remove(&node);
      }
      self.ids.truncate(self.own);
      if self.query.is_empty() {
         return Ok(());
      }
      let list = plain(BoxStyle {
         padding: (0, 9),
         ..COLUMN
      })?;
      let query = self.query.clone();
      let found = people
         .0
         .iter()
         .flat_map(|group| &group.list)
         .filter(|person| person.tag.contains(&query) || person.username.contains(&query));
      for person in found.take(self.shown) {
         let row = self.person(person, false)?;
         list.insert(&row, None);
      }
      self.found.insert(&list, None);
      self.drawn.push(list);
      Ok(())
   }

   fn list(&mut self, people: &Collection) -> Result<(), UiError> {
      for node in self.listed.drain(..) {
         self.rows.remove(&node);
      }
      self.ids.clear();
      if people.0.is_empty() {
         self.add(label(EMPTY, 16, 400, "text-default")?);
      }
      let mut groups = people.0.iter().collect::<Vec<_>>();
      groups.sort_by_key(|group| std::cmp::Reverse(group.list.len()));
      let mut left = self.shown;
      let mut cut = false;
      for group in groups {
         if left == 0 && !group.list.is_empty() {
            cut = true;
            break;
         }
         let head = plain(BoxStyle {
            gap: 6,
            margin: (16, 0),
            ..ROW
         })?;
         head.insert(&label(&group.name, 20, 700, "text-strong")?, None);
         if group.key != DM
            && let Ok(id) = group.key.parse()
         {
            self.ids.push(id);
            let tag = self.tag(Act::CopyServer);
            let menu = Node::create_context_menu(PLAIN)?;
            menu.insert(
               &id_box(tag, &format!("({})", group.key), 16, "text-strong")?,
               None,
            );
            menu.insert(&button(tag, "Copy Server ID", ButtonStyle::Ghost)?, None);
            head.insert(&menu, None);
         }
         self.add(head);
         let grid = plain(BoxStyle {
            gap: 10,
            wrap: true,
            fill: true,
            margin: (3, 0),
            align: Align::Start,
            ..ROW
         })?;
         for person in group.list.iter().take(left) {
            let row = self.person(person, true)?;
            grid.insert(&row, None);
         }
         cut |= group.list.len() > left;
         left = left.saturating_sub(group.list.len());
         self.add(grid);
      }
      if cut {
         self.add(button(MORE, "Load More", ButtonStyle::Secondary)?);
      }
      self.own = self.ids.len();
      self.results(people)
   }

   fn add(&mut self, node: Node) {
      self.rows.insert(&node, None);
      self.listed.push(node);
   }

   fn person(&mut self, person: &Person, owner: bool) -> Result<Node, UiError> {
      self.ids.push(person.id);
      let (profile, copy) = (self.tag(Act::Profile), self.tag(Act::CopyUser));
      let row = plain(BoxStyle {
         gap: 8,
         width: Some(330),
         padding: (4, 4),
         ..ROW
      })?;
      if let Some(icon) = &person.icon
         && let Ok(avatar) = Node::create_avatar(PLAIN, icon, 24)
      {
         let press = Node::create_box(profile, &BoxStyle {
            pressable: true,
            ..COLUMN
         })?;
         press.insert(&avatar, None);
         row.insert(&press, None);
      }
      let words = plain(BoxStyle {
         align: Align::Start,
         ..COLUMN
      })?;
      let mut name = person.tag.clone();
      if owner && person.owner {
         name.push_str(" (owner)");
      }
      let name = label(&name, 14, 400, "text-default")?;
      let _ = name.set_tooltip(Some(&tip(person)));
      words.insert(&name, None);
      let id = id_box(copy, &person.id.to_string(), 14, "text-default")?;
      if self.known.contains(&person.id) {
         let menu = Node::create_context_menu(PLAIN)?;
         menu.insert(&id, None);
         menu.insert(&button(copy, "Copy User ID", ButtonStyle::Ghost)?, None);
         menu.insert(&button(profile, "View Profile", ButtonStyle::Ghost)?, None);
         words.insert(&menu, None);
      } else {
         words.insert(&id, None);
      }
      row.insert(&words, None);
      Ok(row)
   }
}
