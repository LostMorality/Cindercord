//! The rule tester, the two lists of rule cards, and import and export.

use std::{
   cell::RefCell,
   collections::HashSet,
};

use super::{
   RULES,
   exports::sunbird::plugin::ui_handler::Event,
   redraw_others,
   rules::{
      ALL,
      Kind,
      MINE,
      OTHERS,
      Rule,
      regex,
   },
   sunbird::plugin::{
      files::{
         FileError,
         open as open_file,
         save,
         save_as,
      },
      log::{
         Level,
         write,
      },
      types::Icon,
      ui::{
         Align,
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
         Space,
         Stack,
         Text,
         TextStyle,
         UiError,
         mount,
         open_page,
         toast,
      },
   },
};

const FILE: &str = "textreplace-rules.json";

const INERT: u32 = 0;
const PAGE: u32 = 1;
const TESTER: u32 = 2;
const EXPORT: u32 = 3;
const IMPORT: u32 = 4;
/// The search box and Add Rule of the simple rules, the regex ones' following.
const SEARCH: [u32; 2] = [10, 11];
const ADD: [u32; 2] = [20, 21];
/// The parts of the card of rule `id` are `CARD + id * PARTS` and up.
const CARD: u32 = 1000;
const PARTS: u32 = 8;
const HEADER: u32 = 0;
const NAME: u32 = 1;
const FIND: u32 = 2;
const REPLACE: u32 = 3;
const INCLUDES: u32 = 4;
const NOT_INCLUDES: u32 = 5;
const SCOPE: u32 = 6;
const DELETE: u32 = 7;

const DOWN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5.3 9.3a1 1 0 0 1 1.4 0l5.3 5.29 5.3-5.3a1 1 0 1 1 1.4 1.42l-6 6a1 1 0 0 1-1.4 0l-6-6a1 1 0 0 1 0-1.42Z"/></svg>"#;
const RIGHT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M9.3 5.3a1 1 0 0 0 0 1.4l5.29 5.3-5.3 5.3a1 1 0 1 0 1.42 1.4l6-6a1 1 0 0 0 0-1.4l-6-6a1 1 0 0 0-1.42 0Z"/></svg>"#;

const COLUMN: BoxStyle = BoxStyle {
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

/// A line of text whose words change.
struct Words {
   node:  Node,
   style: Style,
}

#[derive(Clone, Copy)]
enum Style {
   Label {
      weight: u32,
   },
   /// Where labels can't be drawn.
   Plain,
   /// A card's name where a box can't be pressed.
   Button,
}

impl Words {
   fn new(text: &str, weight: u32, color: &str) -> Result<Self, UiError> {
      match Node::create_label(INERT, &label(text, weight, color)) {
         Ok(node) => {
            Ok(Self {
               node,
               style: Style::Label { weight },
            })
         },
         Err(UiError::NotOnThisPlatform) => {
            Ok(Self {
               node:  plain(text, TextStyle::Body)?,
               style: Style::Plain,
            })
         },
         Err(err) => Err(err),
      }
   }

   fn set(&self, text: &str, color: &str) {
      let _ = match self.style {
         Style::Label { weight } => self.node.update_label(&label(text, weight, color)),
         Style::Plain => {
            self.node.update(&Component::Text(Text {
               value: text.to_owned(),
               style: TextStyle::Body,
               color: None,
            }))
         },
         Style::Button => self.node.update(&button(text, ButtonStyle::Ghost, false)),
      };
   }
}

struct Card {
   id:    u32,
   title: Words,
   /// What a regex that can't be read is told off with, while the card is open.
   error: Option<Words>,
}

struct Section {
   holder: Node,
   rows:   Node,
   search: Node,
   query:  String,
   add:    Node,
   cards:  Vec<Card>,
}

struct Editor {
   _mounted: Mounted,
   tested:   String,
   outcome:  Words,
   sections: [Section; 2],
   /// The rules whose cards are open.
   opened:   HashSet<u32>,
}

thread_local! {
   static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
}

fn label(text: &str, weight: u32, color: &str) -> Label {
   Label {
      text: text.to_owned(),
      size: 16,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   }
}

fn plain(text: &str, style: TextStyle) -> Result<Node, UiError> {
   Node::create(
      INERT,
      &Component::Text(Text {
         value: text.to_owned(),
         style,
         color: None,
      }),
   )
}

fn stack(gap: Space) -> Stack {
   Stack {
      gap,
      align: Align::Stretch,
      wrap: false,
   }
}

/// A box, or a plain column or row where there are none.
fn boxed(tag: u32, style: &BoxStyle) -> Result<Node, UiError> {
   match Node::create_box(tag, style) {
      Err(UiError::NotOnThisPlatform) => {
         let stack = stack(Space::Sm);
         Node::create(
            tag,
            &if style.row {
               Component::Row(stack)
            } else {
               Component::Column(stack)
            },
         )
      },
      made => made,
   }
}

fn button(label: &str, style: ButtonStyle, disabled: bool) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      // A danger button is solid while active.
      active: style == ButtonStyle::Danger,
      style,
      disabled,
   })
}

fn input(tag: u32, initial: &str, placeholder: &str) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Input(Input {
         initial:     initial.to_owned(),
         placeholder: placeholder.to_owned(),
         style:       InputStyle::Plain,
         multiline:   false,
      }),
   )
}

fn heading(parent: &Node, title: &str, about: Option<&str>) -> Result<(), UiError> {
   parent.insert(&plain(title, TextStyle::Heading)?, None);
   if let Some(about) = about {
      parent.insert(&plain(about, TextStyle::Body)?, None);
   }
   Ok(())
}

fn outcome(tested: &str) -> (String, &'static str) {
   let out = RULES.with_borrow(|rules| rules.apply(tested, ALL));
   if out.is_empty() {
      ("Message with rules applied".to_owned(), "text-muted")
   } else {
      (out, "text-default")
   }
}

fn tester(root: &Node) -> Result<Words, UiError> {
   let body = boxed(INERT, &BoxStyle { gap: 6, ..COLUMN })?;
   heading(&body, "Rule Tester", None)?;
   body.insert(&input(TESTER, "", "Type a message to test rules on")?, None);
   let shown = boxed(INERT, &BoxStyle {
      padding: (12, 10),
      background: Some("input-background-default".to_owned()),
      border: Some("input-border-default".to_owned()),
      border_width: 1,
      radius: 8,
      opacity: 0.7,
      ..COLUMN
   })?;
   let (text, color) = outcome("");
   let words = Words::new(&text, 400, color)?;
   shown.insert(&words.node, None);
   body.insert(&shown, None);
   root.insert(&body, None);
   Ok(words)
}

/// What is wrong with the pattern of a regex rule, as the original words it.
fn fault(rule: &Rule) -> String {
   if rule.find.is_empty() {
      return String::new();
   }
   regex(&rule.find)
      .err()
      .map(|err| format!("SyntaxError: {err}"))
      .unwrap_or_default()
}

fn fields(kind: Kind, rule: &Rule) -> [(u32, &'static str, &'static str, &str); 5] {
   [
      (
         NAME,
         "Name",
         "An optional name to help you identify this rule.",
         &rule.name,
      ),
      (
         FIND,
         "Find",
         match kind {
            Kind::Simple => "The text to replace",
            Kind::Regex => "The regex pattern",
         },
         &rule.find,
      ),
      (
         REPLACE,
         "Replace",
         "The text to replace the found text with",
         &rule.replace,
      ),
      (
         INCLUDES,
         "Only if includes",
         "Optionally, only apply this rule if the message includes this text.",
         &rule.includes,
      ),
      (
         NOT_INCLUDES,
         "Only if not includes",
         "Optionally, only apply this rule if the message does not include this text.",
         &rule.not_includes,
      ),
   ]
}

/// The inside of an open card. Returns its error's line on a regex rule.
fn content(card: &Node, kind: Kind, rule: &Rule) -> Result<Option<Words>, UiError> {
   let tag = CARD + rule.id * PARTS;
   let body = boxed(INERT, &BoxStyle {
      gap: 4,
      padding: (16, 8),
      ..COLUMN
   })?;
   for (part, name, about, value) in fields(kind, rule) {
      let row = boxed(INERT, &BoxStyle {
         row: true,
         gap: 16,
         align: Align::Center,
         ..COLUMN
      })?;
      let named = boxed(INERT, &BoxStyle {
         fill: false,
         width: Some(150),
         min_width: Some(150),
         ..COLUMN
      })?;
      named.insert(&Words::new(name, 500, "text-default")?.node, None);
      row.insert(&named, None);
      let field = boxed(INERT, &COLUMN)?;
      field.insert(&input(tag + part, value, about)?, None);
      row.insert(&field, None);
      body.insert(&row, None);
   }
   let scopes = [
      (MINE, "Apply to your messages (visible to everyone)"),
      (OTHERS, "Apply to others' messages (only visible to you)"),
      (ALL, "Apply to all messages"),
   ];
   let scope = Node::create_select(tag + SCOPE, &Select {
      entries:  scopes
         .iter()
         .map(|(value, label)| {
            SelectEntry {
               value: (*value).to_owned(),
               label: (*label).to_owned(),
            }
         })
         .collect(),
      selected: Some(rule.scope.clone()),
   })?;
   body.insert(&scope, None);
   let error = if kind == Kind::Regex {
      let words = Words::new(&fault(rule), 400, "text-feedback-critical")?;
      body.insert(&words.node, None);
      Some(words)
   } else {
      None
   };
   let delete = Node::create(
      tag + DELETE,
      &button("Delete Rule", ButtonStyle::Danger, false),
   )?;
   let foot = boxed(INERT, &BoxStyle {
      margin: (8, 0),
      ..COLUMN
   })?;
   foot.insert(&delete, None);
   body.insert(&foot, None);
   card.insert(&body, None);
   Ok(error)
}

fn card(rows: &Node, kind: Kind, rule: &Rule, index: usize, open: bool) -> Result<Card, UiError> {
   let card = boxed(INERT, &BoxStyle {
      background: Some("card-background-default".to_owned()),
      border: Some("border-subtle".to_owned()),
      border_width: 1,
      radius: 8,
      ..COLUMN
   })?;
   let tag = CARD + rule.id * PARTS + HEADER;
   let name = rule.title(index);
   let header = Node::create_box(tag, &BoxStyle {
      row: true,
      gap: 8,
      align: Align::Center,
      justify: Justify::Between,
      padding: (16, 12),
      background: open.then(|| "card-secondary-bg".to_owned()),
      radius: 4,
      pressable: true,
      ..COLUMN
   });
   let title = match header {
      Ok(header) => {
         let words = Words::new(&name, 500, "text-default")?;
         header.insert(&words.node, None);
         let arrow = if open { DOWN } else { RIGHT };
         header.insert(
            &Node::create(INERT, &Component::Icon(Icon::Svg(arrow.to_owned())))?,
            None,
         );
         card.insert(&header, None);
         words
      },
      Err(UiError::NotOnThisPlatform) => {
         let node = Node::create(tag, &button(&name, ButtonStyle::Ghost, false))?;
         card.insert(&node, None);
         Words {
            node,
            style: Style::Button,
         }
      },
      Err(err) => return Err(err),
   };
   let error = if open {
      content(&card, kind, rule)?
   } else {
      None
   };
   rows.insert(&card, None);
   Ok(Card {
      id: rule.id,
      title,
      error,
   })
}

fn cards(kind: Kind, query: &str, opened: &HashSet<u32>) -> Result<(Node, Vec<Card>), UiError> {
   let rows = boxed(INERT, &BoxStyle { gap: 8, ..COLUMN })?;
   let list = RULES.with_borrow(|rules| rules.list(kind).to_vec());
   let mut cards = Vec::new();
   for (index, rule) in list
      .iter()
      .enumerate()
      .filter(|(_, rule)| rule.matches(query))
   {
      cards.push(card(&rows, kind, rule, index, opened.contains(&rule.id))?);
   }
   if cards.is_empty() && !query.is_empty() {
      rows.insert(
         &plain("No rules match your search criteria.", TextStyle::Body)?,
         None,
      );
   }
   Ok((rows, cards))
}

fn add_button(kind: Kind) -> Component {
   let full = RULES.with_borrow(|rules| rules.last_is_empty(kind));
   button("Add Rule", ButtonStyle::Primary, full)
}

fn section(root: &Node, kind: Kind) -> Result<Section, UiError> {
   let body = boxed(INERT, &BoxStyle {
      gap: 8,
      margin: (8, 12),
      ..COLUMN
   })?;
   let (title, about) = match kind {
      Kind::Simple => {
         (
            "Simple Replacements",
            "Simple find and replace rules. For example, find 'brb' and replace it with 'be right \
             back'",
         )
      },
      Kind::Regex => {
         (
            "Regex Replacements",
            "More powerful replacements using Regular Expressions. This section is for advanced \
             users. If you don't understand it, just ignore it",
         )
      },
   };
   heading(&body, title, Some(about))?;
   let search = input(SEARCH[kind as usize], "", "Search for a rule...")?;
   body.insert(&search, None);
   let holder = boxed(INERT, &COLUMN)?;
   let (rows, cards) = cards(kind, "", &HashSet::new())?;
   holder.insert(&rows, None);
   body.insert(&holder, None);
   let add = Node::create(ADD[kind as usize], &add_button(kind))?;
   body.insert(&add, None);
   root.insert(&body, None);
   Ok(Section {
      holder,
      rows,
      search,
      query: String::new(),
      add,
      cards,
   })
}

fn share(root: &Node) -> Result<(), UiError> {
   let body = boxed(INERT, &BoxStyle { gap: 8, ..COLUMN })?;
   heading(
      &body,
      "Import and Export",
      Some("Export your rules as a JSON file or import rules to add them to your existing rules."),
   )?;
   let row = Node::create(INERT, &Component::Row(stack(Space::Sm)))?;
   for (tag, name) in [(EXPORT, "Export JSON"), (IMPORT, "Import JSON")] {
      row.insert(
         &Node::create(tag, &button(name, ButtonStyle::Primary, false))?,
         None,
      );
   }
   body.insert(&row, None);
   root.insert(&body, None);
   Ok(())
}

/// Builds the editor and puts it where `show` does.
fn put(show: impl FnOnce(&Node) -> Result<Mounted, UiError>) -> Result<(), UiError> {
   EDITOR.set(None);
   let root = Node::create(PAGE, &Component::Column(stack(Space::Md)))?;
   let outcome = tester(&root)?;
   let sections = [section(&root, Kind::Simple)?, section(&root, Kind::Regex)?];
   share(&root)?;
   let mounted = show(&root)?;
   EDITOR.set(Some(Editor {
      _mounted: mounted,
      tested: String::new(),
      outcome,
      sections,
      opened: HashSet::new(),
   }));
   Ok(())
}

/// Puts the editor on the settings page in place of the notice `key`, where
/// the client takes nodes there.
pub fn embed(key: &str) -> Result<(), UiError> {
   put(|root| mount(&format!("settings-page:{key}"), root))
}

pub fn open() {
   if let Err(err) = put(|root| open_page("TextReplace", root)) {
      write(Level::Warn, &format!("the rules: {}", err.name()));
      toast("Couldn't open the rules");
   }
}

impl Editor {
   /// Draws the cards of `kind` anew.
   fn redraw(&mut self, kind: Kind) {
      let section = &mut self.sections[kind as usize];
      match cards(kind, &section.query, &self.opened) {
         Ok((rows, cards)) => {
            section.holder.remove(&section.rows);
            section.holder.insert(&rows, None);
            section.rows = rows;
            section.cards = cards;
         },
         Err(err) => write(Level::Warn, &format!("the rules: {}", err.name())),
      }
      self.refresh(kind);
   }

   /// Brings what depends on the rules of `kind` up to date.
   fn refresh(&self, kind: Kind) {
      let section = &self.sections[kind as usize];
      let _ = section.add.update(&add_button(kind));
      RULES.with_borrow(|rules| {
         for card in &section.cards {
            let Some((index, rule)) = rules
               .list(kind)
               .iter()
               .enumerate()
               .find(|(_, rule)| rule.id == card.id)
            else {
               continue;
            };
            card.title.set(&rule.title(index), "text-default");
            if let Some(error) = &card.error {
               error.set(&fault(rule), "text-feedback-critical");
            }
         }
      });
      self.test();
   }

   fn test(&self) {
      let (text, color) = outcome(&self.tested);
      self.outcome.set(&text, color);
   }
}

fn with(run: impl FnOnce(&mut Editor)) {
   EDITOR.with_borrow_mut(|editor| {
      if let Some(editor) = editor {
         run(editor);
      }
   });
}

fn part(tag: u32, event: Event) {
   let (id, part) = ((tag - CARD) / PARTS, (tag - CARD) % PARTS);
   let Some((kind, at)) = RULES.with_borrow(|rules| rules.find(id)) else {
      return;
   };
   match (part, event) {
      (HEADER, Event::Press) => {
         RULES.with_borrow_mut(|rules| rules.tidy(kind));
         with(|editor| {
            if !editor.opened.remove(&id) {
               editor.opened.insert(id);
            }
            editor.redraw(kind);
         });
      },
      (DELETE, Event::Press) => {
         RULES.with_borrow_mut(|rules| rules.remove(kind, at));
         with(|editor| {
            editor.opened.remove(&id);
            editor.redraw(kind);
         });
         redraw_others();
      },
      (_, Event::Input(value) | Event::Submit(value)) => {
         let same = RULES.with_borrow_mut(|rules| {
            let mut same = true;
            rules.change(kind, at, |rule| {
               let field = match part {
                  NAME => &mut rule.name,
                  FIND => &mut rule.find,
                  REPLACE => &mut rule.replace,
                  INCLUDES => &mut rule.includes,
                  NOT_INCLUDES => &mut rule.not_includes,
                  SCOPE => &mut rule.scope,
                  _ => return,
               };
               same = *field == value;
               *field = value;
            });
            same
         });
         if !same {
            with(|editor| editor.refresh(kind));
            redraw_others();
         }
      },
      _ => {},
   }
}

async fn export() {
   let json = RULES.with_borrow(|rules| rules.export()).into_bytes();
   let saved = match save_as(FILE.to_owned()).await {
      Ok(Some(file)) => file.write(json).await.map_err(|err| err.name().to_owned()),
      Ok(None) => Ok(()),
      Err(FileError::NotOnThisPlatform) => save(FILE.to_owned(), json).await.map(|_| ()),
      Err(err) => Err(err.name().to_owned()),
   };
   if let Err(err) = saved {
      write(Level::Error, &format!("exporting the rules: {err}"));
   }
}

async fn import() {
   let text = match open_file("Import JSON".to_owned(), vec!["json".to_owned()]).await {
      Ok(Some(file)) => String::from_utf8(file.bytes).ok(),
      Ok(None) => return,
      Err(err) => {
         write(Level::Error, &format!("Failed to import rules: {err}"));
         None
      },
   };
   let added = text.and_then(|text| {
      RULES.with_borrow_mut(|rules| rules.import(text.trim_start_matches('\u{feff}')))
   });
   if added.is_none() {
      toast("Could not import rules. Choose a valid TextReplace JSON file.");
      return;
   }
   with(|editor| {
      for kind in Kind::ALL {
         editor.redraw(kind);
      }
   });
   redraw_others();
   toast("Rules imported successfully.");
}

pub async fn event(tag: u32, event: Event) {
   match (tag, event) {
      (PAGE, Event::Dismissed) => {
         EDITOR.set(None);
         RULES.with_borrow_mut(|rules| {
            for kind in Kind::ALL {
               rules.tidy(kind);
            }
         });
      },
      (TESTER, Event::Input(text) | Event::Submit(text)) => {
         with(|editor| {
            editor.tested = text;
            editor.test();
         })
      },
      (EXPORT, Event::Press) => export().await,
      (IMPORT, Event::Press) => import().await,
      (tag, event) if tag >= CARD => part(tag, event),
      (tag, event) => {
         for kind in Kind::ALL {
            match &event {
               Event::Input(query) | Event::Submit(query) if tag == SEARCH[kind as usize] => {
                  with(|editor| {
                     query.clone_into(&mut editor.sections[kind as usize].query);
                     editor.redraw(kind);
                  });
               },
               Event::Press if tag == ADD[kind as usize] => {
                  RULES.with_borrow_mut(|rules| {
                     rules.tidy(kind);
                     if !rules.last_is_empty(kind) {
                        rules.add(kind);
                     }
                  });
                  with(|editor| {
                     let section = &mut editor.sections[kind as usize];
                     section.query.clear();
                     section.search.set_input("");
                     editor.redraw(kind);
                  });
               },
               _ => {},
            }
         }
      },
   }
}
