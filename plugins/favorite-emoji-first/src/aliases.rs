//! What an alias is, how it is kept, and where it is set: the settings page,
//! the dialog and the row in message menus.

use std::cell::RefCell;

use sunbird_sdk::{
   ComposerOp,
   NoticesOp,
   Surface,
   ToastKind,
   toast_args,
};

use crate::{
   SET_ALIAS,
   STATE,
   change,
   exports::sunbird::plugin::ui_handler::Event as UiEvent,
   page::{
      self,
      words,
      wrong,
   },
   sunbird::plugin::{
      json::{
         Kind as JsonKind,
         Value,
      },
      log::{
         Level,
         write,
      },
      settings::{
         self,
         Field,
         FieldKind,
         Kind,
         Spec,
         define,
         define_page,
      },
      storage,
      surfaces::call,
      ui::{
         Align,
         Button,
         ButtonStyle,
         Component,
         Dialog,
         DialogSize,
         Input,
         InputStyle,
         Mounted,
         Node,
         Space,
         Stack,
         UiError,
         open_dialog,
         toast,
      },
   },
};

const KEY: &str = "emoji-aliases";
/// The text field that held them up to 1.0.
const OLD: &str = "aliases";
/// The most emojis the row in a message's menu lists.
const MOST_ROWS: usize = 25;

const TAG_INERT: u32 = 0;
const TAG_ALIAS: u32 = 1;
const TAG_SAVE: u32 = 2;
const TAG_CLEAR: u32 = 3;
const TAG_ROOTS: u32 = 100;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Emoji {
   /// A custom emoji's.
   pub id:         Option<u64>,
   pub name:       String,
   /// One that isn't custom, as it is written. Unknown for one kept by name.
   pub surrogates: Option<String>,
   pub animated:   bool,
}

impl Emoji {
   /// What a message has for it.
   pub fn typed(&self) -> String {
      match (self.id, &self.surrogates) {
         (Some(id), _) => {
            let kind = if self.animated { "a" } else { "" };
            format!("<{kind}:{}:{id}>", self.name)
         },
         (None, Some(written)) => written.clone(),
         (None, None) => format!(":{}:", self.name),
      }
   }

   /// Fills in what Discord's own list of emoji knows of one that isn't custom:
   /// its name, or how it is written.
   fn known(mut self) -> Self {
      if self.id.is_some() {
         return self;
      }
      if let Some(written) = &self.surrogates {
         if self.name == *written
            && let Some(name) = name_of(written)
         {
            self.name = name.to_owned();
         }
      } else {
         self.surrogates = written(&self.name).map(str::to_owned);
      }
      self
   }

   fn is(&self, other: &Self) -> bool {
      match (self.id, other.id) {
         (Some(one), Some(two)) => one == two,
         (None, None) => {
            match (&self.surrogates, &other.surrogates) {
               (Some(one), Some(two)) => one == two,
               _ => self.name.eq_ignore_ascii_case(&other.name),
            }
         },
         _ => false,
      }
   }

   /// The emoji alone, which a line of text can show unless it is custom.
   pub fn shown(&self) -> String {
      self
         .surrogates
         .clone()
         .unwrap_or_else(|| format!(":{}:", self.name))
   }

   /// `text` when it is one emoji and nothing else.
   fn read(text: &str) -> Option<Self> {
      let text = text.trim();
      let mut found = emojis(text);
      if found.len() == 1 && found[0].typed() == text {
         return found.pop().map(Self::known);
      }
      let name = text.strip_prefix(':')?.strip_suffix(':')?;
      (!name.is_empty() && !name.contains(':')).then(|| {
         Self {
            name: name.to_owned(),
            ..Self::default()
         }
         .known()
      })
   }
}

/// Discord's emoji in the order of its picker, each with its names.
const TABLE: &str = include_str!("emojis.txt");

fn table() -> impl Iterator<Item = (&'static str, &'static str)> {
   TABLE.lines().filter_map(|line| line.split_once(' '))
}

/// The letters of an emoji without its skin tone.
fn bare(emoji: &str) -> impl Iterator<Item = char> {
   emoji
      .chars()
      .filter(|letter| !matches!(letter, '\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}'))
}

/// The name Discord shows for `emoji`, whatever its skin tone.
fn name_of(emoji: &str) -> Option<&'static str> {
   table()
      .find(|(known, _)| bare(known).eq(bare(emoji)))
      .and_then(|(_, names)| names.split(' ').next())
}

fn written(name: &str) -> Option<&'static str> {
   let name = name.to_lowercase();
   table()
      .find(|(_, names)| names.split(' ').any(|known| known == name))
      .map(|(emoji, _)| emoji)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alias {
   pub alias: String,
   pub emoji: Emoji,
}

struct Open {
   tag:    u32,
   /// What the alias is for, none in the dialog that deletes them all.
   emoji:  Option<Emoji>,
   typed:  String,
   error:  Node,
   save:   Node,
   _shown: Mounted,
   _nodes: Vec<Node>,
}

thread_local! {
   static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
   static ROOTS: RefCell<u32> = const { RefCell::new(0) };
}

fn quoted(text: &str) -> String {
   let mut out = String::from('"');
   for letter in text.chars() {
      match letter {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         letter if letter < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(letter))),
         letter => out.push(letter),
      }
   }
   out.push('"');
   out
}

fn to_json(all: &[Alias]) -> String {
   let all = all
      .iter()
      .map(|Alias { alias, emoji }| {
         let maybe =
            |text: Option<String>| text.map_or_else(|| "null".to_owned(), |text| quoted(&text));
         format!(
            "{{\"alias\":{},\"id\":{},\"name\":{},\"surrogates\":{},\"animated\":{}}}",
            quoted(alias),
            maybe(emoji.id.map(|id| id.to_string())),
            quoted(&emoji.name),
            maybe(emoji.surrogates.clone()),
            emoji.animated
         )
      })
      .collect::<Vec<_>>();
   format!("[{}]", all.join(","))
}

fn from_json(json: &Value) -> Vec<Alias> {
   json
      .items()
      .iter()
      .filter_map(|one| {
         let text = |key: &str| one.get(key).and_then(|value| value.text());
         Some(Alias {
            alias: text("alias").filter(|alias| !alias.is_empty())?,
            emoji: Emoji {
               id:         text("id").and_then(|id| id.parse().ok()),
               name:       text("name").filter(|name| !name.is_empty())?,
               surrogates: text("surrogates"),
               animated:   one.get("animated").and_then(|on| on.boolean()) == Some(true),
            }
            .known(),
         })
      })
      .collect()
}

/// The `alias = emoji` lines of the text field.
fn from_lines(text: &str) -> Vec<Alias> {
   let mut all = Vec::<Alias>::new();
   for line in text.lines() {
      let Some((alias, emoji)) = line.split_once('=') else {
         continue;
      };
      let alias = alias.trim().trim_matches(':').to_lowercase();
      if let Some(emoji) = Emoji::read(emoji)
         && !alias.is_empty()
         && all.iter().all(|one| one.alias != alias)
      {
         all.push(Alias { alias, emoji });
      }
   }
   all.sort_by(|one, two| one.alias.cmp(&two.alias));
   all
}

pub fn save(all: &[Alias]) -> Result<(), String> {
   storage::set(KEY, &to_json(all)).map_err(|err| format!("saving emoji aliases: {err:?}"))
}

/// The aliases kept, or those of the text field, which go where they are kept
/// now.
pub fn load() -> Vec<Alias> {
   if let Some(kept) = storage::get(KEY) {
      let Some(json) = Value::parse(&kept) else {
         write(Level::Warn, "the saved emoji aliases can't be read");
         return Vec::new();
      };
      return from_json(&json);
   }
   // A saved value only shows for a setting on the page.
   define(&[Spec {
      key:         OLD.to_owned(),
      title:       "Emoji aliases".to_owned(),
      description: None,
      kind:        Kind::Multiline(String::new()),
   }]);
   let all = match settings::get(OLD) {
      settings::Value::Text(text) => from_lines(&text),
      _ => Vec::new(),
   };
   if !all.is_empty()
      && let Err(err) = save(&all)
   {
      write(Level::Warn, &err);
   }
   all
}

/// Whether `letter` starts an emoji on its own, or only with the mark after
/// it that asks for one.
fn pictograph(letter: char) -> Option<bool> {
   match letter {
      '\u{1F000}'..='\u{1FAFF}'
      | '\u{231A}'
      | '\u{231B}'
      | '\u{23E9}'..='\u{23EC}'
      | '\u{23F0}'
      | '\u{23F3}'
      | '\u{25FD}'
      | '\u{25FE}'
      | '\u{2614}'
      | '\u{2615}'
      | '\u{2648}'..='\u{2653}'
      | '\u{267F}'
      | '\u{2693}'
      | '\u{26A1}'
      | '\u{26AA}'
      | '\u{26AB}'
      | '\u{26BD}'
      | '\u{26BE}'
      | '\u{26C4}'
      | '\u{26C5}'
      | '\u{26CE}'
      | '\u{26D4}'
      | '\u{26EA}'
      | '\u{26F2}'
      | '\u{26F3}'
      | '\u{26F5}'
      | '\u{26FA}'
      | '\u{26FD}'
      | '\u{2705}'
      | '\u{270A}'
      | '\u{270B}'
      | '\u{2728}'
      | '\u{274C}'
      | '\u{274E}'
      | '\u{2753}'..='\u{2755}'
      | '\u{2757}'
      | '\u{2795}'..='\u{2797}'
      | '\u{27B0}'
      | '\u{27BF}'
      | '\u{2B1B}'
      | '\u{2B1C}'
      | '\u{2B50}'
      | '\u{2B55}' => Some(true),
      '\u{A9}'
      | '\u{AE}'
      | '\u{203C}'
      | '\u{2049}'
      | '\u{2122}'
      | '\u{2139}'
      | '\u{2194}'..='\u{21AA}'
      | '\u{2300}'..='\u{23FF}'
      | '\u{24C2}'
      | '\u{25AA}'..='\u{25FC}'
      | '\u{2600}'..='\u{27BF}'
      | '\u{2934}'
      | '\u{2935}'
      | '\u{2B05}'..='\u{2B07}'
      | '\u{3030}'
      | '\u{303D}'
      | '\u{3297}'
      | '\u{3299}'
      | '#'
      | '*'
      | '0'..='9' => Some(false),
      _ => None,
   }
}

/// How many bytes the emoji at the start of `text` has.
fn emoji_len(text: &str) -> Option<usize> {
   const SHOWN: char = '\u{FE0F}';
   const KEYCAP: char = '\u{20E3}';
   const JOINER: char = '\u{200D}';
   let mut letters = text.char_indices().peekable();
   let (_, first) = letters.next()?;
   let regional = |letter: char| ('\u{1F1E6}'..='\u{1F1FF}').contains(&letter);
   if regional(first) {
      let (at, second) = letters.next()?;
      return regional(second).then(|| at + second.len_utf8());
   }
   let mut alone = pictograph(first)?;
   let mut end = first.len_utf8();
   while let Some(&(at, letter)) = letters.peek() {
      let joined = letter == JOINER;
      match letter {
         SHOWN => alone = true,
         KEYCAP => alone |= matches!(first, '#' | '*' | '0'..='9'),
         JOINER | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0020}'..='\u{E007F}' => {},
         _ => break,
      }
      letters.next();
      end = at + letter.len_utf8();
      if joined && let Some(&(at, next)) = letters.peek() {
         if pictograph(next).is_none() {
            break;
         }
         letters.next();
         end = at + next.len_utf8();
      }
   }
   alone.then_some(end)
}

/// The emojis in a message's text, each once.
pub fn emojis(text: &str) -> Vec<Emoji> {
   let mut found = Vec::<Emoji>::new();
   let mut add = |emoji: Emoji| {
      if found.iter().all(|one| !one.is(&emoji)) {
         found.push(emoji);
      }
   };
   let mut rest = text;
   while let Some(first) = rest.chars().next() {
      let custom = rest
         .strip_prefix("<a:")
         .map(|inner| (inner, true))
         .or_else(|| rest.strip_prefix("<:").map(|inner| (inner, false)))
         .and_then(|(inner, animated)| {
            let (name, after) = inner.split_once(':')?;
            let (id, after) = after.split_once('>')?;
            let named =
               !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            let emoji = Emoji {
               id: Some(id.parse().ok()?),
               name: named.then(|| name.to_owned())?,
               surrogates: None,
               animated,
            };
            Some((emoji, after))
         });
      if let Some((emoji, after)) = custom {
         add(emoji);
         rest = after;
      } else if let Some(len) = emoji_len(rest) {
         add(Emoji {
            name: rest[..len].to_owned(),
            surrogates: Some(rest[..len].to_owned()),
            ..Emoji::default()
         });
         rest = &rest[len..];
      } else {
         rest = &rest[first.len_utf8()..];
      }
   }
   found
}

/// What is wrong with `alias` as one for `emoji`.
pub fn refused(alias: &str, emoji: &Emoji, all: &[Alias]) -> Option<&'static str> {
   let alias = normal(alias);
   if alias.is_empty() {
      return Some("Alias is required.");
   }
   let fits = (2..=32).contains(&alias.len())
      && alias
         .bytes()
         .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
   if !fits {
      return Some(
         "Alias must be 2-32 characters and only use lowercase letters, numbers, or underscores.",
      );
   }
   all.iter()
      .any(|one| one.alias == alias && !one.emoji.is(emoji))
      .then_some("Duplicate alias")
}

pub fn normal(alias: &str) -> String {
   alias.trim().trim_matches(':').to_lowercase()
}

/// Gives `emoji` the alias `alias` in place of any it had.
pub fn set(all: &mut Vec<Alias>, alias: &str, emoji: Emoji) {
   let alias = normal(alias);
   all.retain(|one| one.alias != alias && !one.emoji.is(&emoji));
   all.push(Alias { alias, emoji });
   all.sort_by(|one, two| one.alias.cmp(&two.alias));
}

fn alias_of(emoji: &Emoji) -> Option<String> {
   STATE.with_borrow(|state| {
      state
         .aliases
         .iter()
         .find(|one| one.emoji.is(emoji))
         .map(|one| one.alias.clone())
   })
}

/// Lists the aliases on the settings page.
pub fn show_page() {
   if page::draw() {
      let notice = |key: &str, title: &str| {
         Field {
            key:         key.to_owned(),
            title:       title.to_owned(),
            description: None,
            kind:        FieldKind::Notice(false),
         }
      };
      define_page(&[
         notice(page::LIST, "Manage your emoji aliases."),
         notice(page::CLEAR, "Delete all aliases."),
      ]);
      return;
   }
   let field = |key: String, title: &str, description: &str, kind: FieldKind| {
      Field {
         key,
         title: title.to_owned(),
         description: (!description.is_empty()).then(|| description.to_owned()),
         kind,
      }
   };
   let notice = || FieldKind::Notice(false);
   let button = || FieldKind::Basic(Kind::Button(None));
   let all = STATE.with_borrow(|state| state.aliases.clone());
   let mut fields = Vec::with_capacity(all.len() * 3 + 2);
   if all.is_empty() {
      fields.push(field(
         "none".to_owned(),
         "No aliases set yet.",
         "",
         notice(),
      ));
   }
   for Alias { alias, emoji } in &all {
      let shown = match (emoji.id, &emoji.surrogates) {
         (None, Some(written)) => written.clone(),
         (Some(_), _) => format!("{} :{}:", emoji.typed(), escaped(&emoji.name)),
         (None, None) => format!(":{}:", escaped(&emoji.name)),
      };
      let title = format!("**:{}:** → {shown}", escaped(alias));
      fields.push(field(format!("line:{alias}"), &title, "", notice()));
      fields.push(field(format!("edit:{alias}"), "Edit", "pencil", button()));
      fields.push(field(
         format!("remove:{alias}"),
         "Remove",
         "danger",
         button(),
      ));
   }
   if !all.is_empty() {
      fields.push(field("row:".to_owned(), "", "", notice()));
      fields.push(field(
         "clear".to_owned(),
         "Delete all aliases",
         "critical",
         button(),
      ));
   }
   define_page(&fields);
}

/// A name as markdown shows it.
fn escaped(name: &str) -> String {
   name.replace('_', "\\_")
}

/// A button on the settings page.
pub fn pressed(key: &str) {
   if key == "clear" {
      tell(ask_clear());
      return;
   }
   let Some((what, alias)) = key.split_once(':') else {
      return;
   };
   if what == "remove" {
      remove(alias);
      return;
   }
   let emoji = STATE.with_borrow(|state| {
      state
         .aliases
         .iter()
         .find(|one| one.alias == alias)
         .map(|one| one.emoji.clone())
   });
   if let Some(emoji) = emoji {
      tell(ask_alias(emoji));
   }
}

fn remove(alias: &str) {
   match change(|all| all.retain(|one| one.alias != alias)) {
      Ok(()) => told(&format!("Removed alias :{alias}:"), ToastKind::Success),
      Err(err) => {
         write(Level::Error, &err);
         told("Failed to remove alias.", ToastKind::Critical);
      },
   }
}

/// Says `text` in Discord's green or red toast.
fn told(text: &str, kind: ToastKind) {
   if call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(text, kind),
   )
   .is_err()
   {
      toast(text);
   }
}

fn tell(opened: Result<(), UiError>) {
   if let Err(err) = opened {
      toast(&format!("Couldn't open the dialog: {}", err.name()));
   }
}

/// The emoji `on` of a menu's `context`, named as it is in the message, on it
/// or in the message box. `None` when Discord did not say which it is.
fn pressed_emoji(on: &Value, context: &Value, all: &[Emoji]) -> Option<Emoji> {
   let text = |json: &Value, key: &str| json.get(key).and_then(|value| value.text());
   if let Some(written) = text(on, "text") {
      return emojis(&written).pop().map(Emoji::known);
   }
   let id = text(on, "id")?.parse::<u64>().ok()?;
   let is = |emoji: &Emoji| emoji.id == Some(id);
   if let Some(emoji) = all.iter().find(|emoji| is(emoji)) {
      return Some(emoji.clone());
   }
   let reactions = context.get("message").and_then(|message| message.get("reactions"));
   let reacted = reactions.and_then(|list| {
      list
         .items()
         .iter()
         .filter_map(|reaction| reaction.get("emoji"))
         .find(|emoji| emoji.get("id").and_then(|own| own.unsigned()) == Some(id))
   });
   if let Some(emoji) = reacted {
      return Some(Emoji {
         id:         Some(id),
         name:       text(&emoji, "name")?,
         surrogates: None,
         animated:   emoji.get("animated").and_then(|on| on.boolean()) == Some(true),
      });
   }
   let draft = call(Surface::Composer.name(), ComposerOp::GetDraft.name(), "{}")
      .ok()
      .and_then(|draft| text(&Value::parse(&draft)?, "text"))
      .unwrap_or_default();
   if let Some(emoji) = emojis(&draft).into_iter().find(is) {
      return Some(emoji);
   }
   Some(Emoji {
      id: Some(id),
      name: text(on, "name")?,
      animated: on.get("animated").and_then(|on| on.boolean()) == Some(true),
      ..Emoji::default()
   })
}

/// The emojis a message's menu is for, by the menu's `context`: the one the
/// pointer was on when Discord says so, else all in the message.
fn menu_emojis(context: &Value) -> Vec<Emoji> {
   let content = context
      .get("message")
      .and_then(|message| message.get("content")?.text())
      .unwrap_or_default();
   let mut all = emojis(&content);
   match context.get("emoji").map(|on| (on.kind(), on)) {
      // The host tells, and it was no emoji.
      Some((JsonKind::Null, _)) => return Vec::new(),
      Some((_, on)) => {
         if let Some(emoji) = pressed_emoji(&on, context, &all) {
            return vec![emoji];
         }
      },
      None => {},
   }
   let on = ["src", "url"].into_iter().find_map(|key| {
      let link = context.get(key)?.text()?;
      let (_, file) = link.split_once("/emojis/")?;
      let digits = file.bytes().take_while(u8::is_ascii_digit).count();
      file[..digits].parse::<u64>().ok()
   });
   if on.is_some() && all.iter().any(|one| one.id == on) {
      all.retain(|one| one.id == on);
   }
   all.truncate(MOST_ROWS);
   all
}

/// The row that sets an alias, in the menu of a message with an emoji.
pub fn menu_rows(request: &Value) -> Option<String> {
   let label = |emoji: &Emoji| {
      if alias_of(emoji).is_some() {
         "Edit alias"
      } else {
         "Set alias"
      }
   };
   let all = menu_emojis(&request.get("context")?);
   let (text, children) = match &all[..] {
      [] => return None,
      [one] => (label(one), String::new()),
      several => {
         let rows = several
            .iter()
            .enumerate()
            .map(|(at, emoji)| {
               format!(
                  "{{\"id\":\"{at}\",\"label\":{}}}",
                  quoted(&format!("{} for {}", label(emoji), emoji.shown()))
               )
            })
            .collect::<Vec<_>>();
         ("Set alias", format!(",\"children\":[{}]", rows.join(",")))
      },
   };
   Some(format!(
      "[{{\"id\":\"{SET_ALIAS}\",\"label\":\"{text}\",\"group\":[\"favorite-emoji\",\"\
       unfavorite-emoji\",\"copy-link\",\"copy-text\",\"copy-message-link\"]{children}}}]"
   ))
}

pub fn menu_pressed(pressed: &Value) {
   let Some(context) = pressed.get("context") else {
      return;
   };
   let at = pressed
      .get("child")
      .and_then(|child| child.text()?.parse::<usize>().ok())
      .unwrap_or(0);
   if let Some(emoji) = menu_emojis(&context).into_iter().nth(at) {
      tell(ask_alias(emoji.known()));
   }
}

fn column() -> Component {
   Component::Column(Stack {
      gap:   Space::Sm,
      align: Align::Stretch,
      wrap:  false,
   })
}

fn button(label: &str, style: ButtonStyle, disabled: bool) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style,
      // Solid, for a button that deletes.
      active: matches!(style, ButtonStyle::Danger),
      disabled,
   })
}

fn next_root() -> u32 {
   ROOTS.with_borrow_mut(|root| {
      *root = (*root + 1) % 1000;
      TAG_ROOTS + *root
   })
}

/// Opens the dialog that sets the alias of `emoji`.
fn ask_alias(emoji: Emoji) -> Result<(), UiError> {
   let typed = alias_of(&emoji).unwrap_or_default();
   let refusal = STATE.with_borrow(|state| refused(&typed, &emoji, &state.aliases));
   let tag = next_root();
   let root = Node::create(tag, &column())?;
   let about = words(
      &format!("Set an alias for {}", emoji.shown()),
      400,
      "text-default",
   )?;
   let input = Node::create(
      TAG_ALIAS,
      &Component::Input(Input {
         initial:     typed.clone(),
         placeholder: "Alias, e.g. \"sob\"".to_owned(),
         style:       InputStyle::Plain,
         multiline:   false,
      }),
   )?;
   let error = Node::create_label(TAG_INERT, &wrong(refusal.unwrap_or_default()))?;
   for node in [&about, &input, &error] {
      root.insert(node, None);
   }
   let save = Node::create(
      TAG_SAVE,
      &button("Save", ButtonStyle::Primary, refusal.is_some()),
   )?;
   show(
      "Set alias",
      tag,
      root,
      save,
      Some(emoji),
      typed,
      error,
      vec![about, input],
   )
}

/// Asks before every alias goes.
fn ask_clear() -> Result<(), UiError> {
   let tag = next_root();
   let root = Node::create(tag, &column())?;
   let about = words(
      "This will remove every emoji alias you saved.",
      400,
      "text-default",
   )?;
   root.insert(&about, None);
   let clear = Node::create(
      TAG_CLEAR,
      &button("Delete all aliases", ButtonStyle::Danger, false),
   )?;
   show(
      "Delete all aliases",
      tag,
      root,
      clear,
      None,
      String::new(),
      about,
      Vec::new(),
   )
}

#[expect(clippy::too_many_arguments, reason = "the parts of one dialog")]
fn show(
   title: &str,
   tag: u32,
   root: Node,
   main: Node,
   emoji: Option<Emoji>,
   typed: String,
   error: Node,
   mut nodes: Vec<Node>,
) -> Result<(), UiError> {
   let footer = Node::create(
      TAG_INERT,
      &Component::Row(Stack {
         gap:   Space::Sm,
         align: Align::Center,
         wrap:  false,
      }),
   )?;
   footer.insert(&main, None);
   OPEN.take();
   let shown = open_dialog(
      &Dialog {
         title:    title.to_owned(),
         subtitle: None,
         size:     DialogSize::Small,
      },
      &root,
      Some(&footer),
   )?;
   nodes.extend([root, footer]);
   OPEN.set(Some(Open {
      tag,
      emoji,
      typed,
      error,
      save: main,
      _shown: shown,
      _nodes: nodes,
   }));
   Ok(())
}

pub fn dialog_event(tag: u32, event: UiEvent) {
   match (tag, event) {
      (page::ASK_CLEAR, UiEvent::Press) => tell(ask_clear()),
      (tag, UiEvent::Dismissed) => {
         OPEN.with_borrow_mut(|open| open.take_if(|open| open.tag == tag));
      },
      (TAG_ALIAS, UiEvent::Input(typed)) => check(typed),
      (TAG_ALIAS, UiEvent::Submit(typed)) => {
         check(typed);
         save_typed();
      },
      (TAG_SAVE, UiEvent::Press) => save_typed(),
      (TAG_CLEAR, UiEvent::Press) => {
         OPEN.take();
         match change(Vec::clear) {
            Ok(()) => told("Deleted all emoji aliases.", ToastKind::Success),
            Err(err) => {
               write(Level::Error, &err);
               told("Failed to delete aliases.", ToastKind::Critical);
            },
         }
      },
      (tag, event) => {
         if let Some(alias) = page::event(tag, event) {
            remove(&alias);
         }
      },
   }
}

/// Says what is wrong with what was typed.
fn check(typed: String) {
   OPEN.with_borrow_mut(|open| {
      let Some(Open {
         emoji: Some(emoji),
         typed: held,
         error,
         save,
         ..
      }) = open
      else {
         return;
      };
      let refusal = STATE.with_borrow(|state| refused(&typed, emoji, &state.aliases));
      *held = typed;
      let drawn = error
         .update_label(&wrong(refusal.unwrap_or_default()))
         .and_then(|()| save.update(&button("Save", ButtonStyle::Primary, refusal.is_some())));
      if let Err(err) = drawn {
         write(Level::Warn, &format!("the alias dialog: {}", err.name()));
      }
   });
}

fn save_typed() {
   let Some((emoji, typed)) = OPEN.with_borrow(|open| {
      let open = open.as_ref()?;
      Some((open.emoji.clone()?, open.typed.clone()))
   }) else {
      return;
   };
   if STATE
      .with_borrow(|state| refused(&typed, &emoji, &state.aliases))
      .is_some()
   {
      return;
   }
   let shown = emoji.shown();
   match change(|all| set(all, &typed, emoji)) {
      Ok(()) => {
         OPEN.take();
         told(&format!("Alias set for {shown}."), ToastKind::Success);
      },
      Err(err) => {
         write(Level::Error, &err);
         OPEN.with_borrow(|open| {
            if let Some(open) = open {
               let _ = open.error.update_label(&wrong("Failed to save alias."));
            }
         });
      },
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn custom(name: &str, id: u64) -> Emoji {
      Emoji {
         id: Some(id),
         name: name.to_owned(),
         ..Emoji::default()
      }
   }

   #[test]
   fn a_messages_emojis_are_found_once_each() {
      let found = emojis("hi <:gg:12> 😭😭 1 © <a:dance:13> 👨‍👩‍👧 1️⃣ 🇺🇸 ❤️ <:gg:12>");
      let typed: Vec<_> = found.iter().map(Emoji::typed).collect();
      assert_eq!(typed, [
         "<:gg:12>",
         "😭",
         "<a:dance:13>",
         "👨‍👩‍👧",
         "1️⃣",
         "🇺🇸",
         "❤️"
      ]);
   }

   #[test]
   fn a_keycap_is_an_emoji_with_or_without_its_selector() {
      assert_eq!(emoji_len("1\u{20E3}"), Some(4));
      assert_eq!(emoji_len("1\u{FE0F}\u{20E3}!"), Some(7));
      assert_eq!(emoji_len("1"), None);
      assert_eq!(emoji_len("\u{A9}\u{20E3}"), None);
   }

   #[test]
   fn the_old_text_field_is_read() {
      let all = from_lines("lol = :joy:\ngg=<:name:12>\n:Sad: = 😭\nbad\nx = two words");
      let typed: Vec<_> = all
         .iter()
         .map(|one| (one.alias.as_str(), one.emoji.typed()))
         .collect();
      assert_eq!(typed, [
         ("gg", "<:name:12>".to_owned()),
         ("lol", "😂".to_owned()),
         ("sad", "😭".to_owned()),
      ]);
   }

   #[test]
   fn an_emoji_has_one_alias_and_an_alias_one_emoji() {
      let mut all = Vec::new();
      set(&mut all, "one", custom("gg", 12));
      set(&mut all, ":Two:", custom("gg", 12));
      assert_eq!(all.len(), 1);
      assert_eq!(all[0].alias, "two");
      assert_eq!(refused("two", &custom("gg", 12), &all), None);
      assert_eq!(
         refused("two", &custom("other", 13), &all),
         Some("Duplicate alias")
      );
      assert_eq!(
         refused(" ", &custom("other", 13), &all),
         Some("Alias is required.")
      );
      assert!(refused("no spaces", &custom("other", 13), &all).is_some());
   }
}
