//! The dialog that creates and edits a tag.

use crate::{
   sunbird::plugin::{
      types::Icon,
      ui::{
         Align,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Dialog,
         DialogSize,
         Input,
         InputStyle,
         Justify,
         Label,
         Mounted,
         Node,
         Space,
         Stack,
         UiError,
         open_dialog,
      },
   },
   tags::{
      Entry,
      TagArgument,
      arguments,
   },
};

pub const ROOT: u32 = 0;
pub const NAME: u32 = 1;
pub const RESPONSE: u32 = 2;
pub const GUIDE: u32 = 3;
pub const CANCEL: u32 = 4;
pub const SAVE: u32 = 5;
const PLAIN: u32 = 6;

const EXAMPLE: &str = "Hello {{user}}! I am feeling {{mood = great}}.";
const RESERVED: &str = "The argument name \"ephemeral\" is reserved and cannot be used.";
const GUIDE_LINES: [&str; 5] = [
   "Your response can include variables wrapped in double curly braces which will become command \
    arguments, for example `Hello {{user}}`.",
   "You can specify arguments with default values by using an equals sign, for example `Hello \
    {{user = pal}}`.",
   "**Example Command response:** `Hello {{user}}! I am feeling {{mood = great}}.`",
   "**Example usage:** `/greet user:@Clyde`",
   "**Example output:** `Hello @Clyde! I am feeling great.`",
];

pub const COLUMN: BoxStyle = BoxStyle {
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

pub struct Editor {
   /// The name of the tag being edited, empty for a new one.
   old:       String,
   tag:       Entry,
   notice:    Node,
   detected:  Node,
   guide:     Node,
   opener:    Node,
   chevron:   Node,
   save:      Node,
   /// What the parts that change hold now.
   warning:   Option<Node>,
   arguments: Option<Node>,
   lines:     Option<Node>,
   _root:     Node,
   _footer:   Node,
   _dialog:   Mounted,
}

pub fn boxed(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(PLAIN, style)
}

pub fn words(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(PLAIN, &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
}

fn section(title: &str) -> Result<Node, UiError> {
   let section = boxed(&BoxStyle { gap: 8, ..COLUMN })?;
   section.insert(&words(title, 16, 500, "text-default")?, None);
   Ok(section)
}

fn field(tag: u32, initial: &str, placeholder: &str, multiline: bool) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Input(Input {
         initial: initial.to_owned(),
         placeholder: placeholder.to_owned(),
         style: InputStyle::Plain,
         multiline,
      }),
   )
}

fn button(label: &str, style: ButtonStyle, disabled: bool) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style,
      active: false,
      disabled,
   })
}

fn mana(name: &str) -> Component {
   Component::Icon(Icon::Mana(name.to_owned()))
}

/// Puts `new` in `slot` in the place of what it held.
fn swap(slot: &Node, held: &mut Option<Node>, new: Option<Node>) {
   if let Some(old) = held.take() {
      slot.remove(&old);
   }
   if let Some(new) = &new {
      slot.insert(new, None);
   }
   *held = new;
}

fn warning(text: &str) -> Result<Node, UiError> {
   let around = boxed(&BoxStyle {
      padding: (12, 8),
      margin: (0, 12),
      background: Some("background-feedback-mod-critical".to_owned()),
      border: Some("background-feedback-critical".to_owned()),
      border_width: 1,
      radius: 8,
      ..COLUMN
   })?;
   around.insert(&words(text, 14, 400, "text-feedback-critical")?, None);
   Ok(around)
}

fn detected(arguments: &[TagArgument]) -> Result<Node, UiError> {
   let section = section("Detected Arguments")?;
   for argument in arguments {
      let line = boxed(&BoxStyle {
         row: true,
         gap: 4,
         wrap: true,
         ..COLUMN
      })?;
      line.insert(&words("\u{2014}", 14, 400, "text-default")?, None);
      line.insert(&words(&argument.name, 14, 700, "text-default")?, None);
      if let Some(default) = argument.default.as_ref().filter(|text| !text.is_empty()) {
         let default = format!("(default: {default})");
         line.insert(&words(&default, 14, 400, "text-default")?, None);
      }
      section.insert(&line, None);
   }
   Ok(section)
}

fn guide() -> Result<Node, UiError> {
   let lines = boxed(&BoxStyle {
      gap: 12,
      padding: (12, 8),
      margin: (4, 0),
      ..COLUMN
   })?;
   let (rules, examples) = GUIDE_LINES.split_at(2);
   for line in rules {
      lines.insert(&Node::create_markup(PLAIN, line)?, None);
   }
   let together = boxed(&COLUMN)?;
   for line in examples {
      together.insert(&Node::create_markup(PLAIN, line)?, None);
   }
   lines.insert(&together, None);
   Ok(lines)
}

/// The header of the guide, filled while it is open.
fn header(open: bool) -> BoxStyle {
   BoxStyle {
      row: true,
      gap: 8,
      align: Align::Center,
      justify: Justify::Between,
      padding: (16, 12),
      background: open.then(|| "card-secondary-bg".to_owned()),
      radius: 4,
      pressable: true,
      ..COLUMN
   }
}

impl Editor {
   /// Opens for `initial`, a new tag when it has no name. `taken` tells which
   /// names other tags have.
   pub fn open(initial: Entry, taken: impl Fn(&str) -> bool) -> Result<Self, UiError> {
      let edits = !initial.name.is_empty();
      let tag = Entry {
         message: initial.message.replace("\\n", "\n"),
         name:    initial.name.clone(),
      };
      let root = Node::create_box(ROOT, &COLUMN)?;
      let notice = boxed(&COLUMN)?;
      root.insert(&notice, None);

      let name = section("Name")?;
      name.insert(&field(NAME, &tag.name, "greet", false)?, None);
      root.insert(&name, None);
      let response = boxed(&BoxStyle {
         margin: (12, 0),
         ..COLUMN
      })?;
      let inside = section("Response")?;
      inside.insert(&field(RESPONSE, &tag.message, EXAMPLE, true)?, None);
      response.insert(&inside, None);
      root.insert(&response, None);
      let detected = boxed(&COLUMN)?;
      root.insert(&detected, None);

      let guide = boxed(&BoxStyle {
         padding: (4, 4),
         margin: (12, 0),
         background: Some("card-background-default".to_owned()),
         border: Some("border-subtle".to_owned()),
         border_width: 1,
         radius: 8,
         ..COLUMN
      })?;
      let opener = Node::create_box(GUIDE, &header(false))?;
      let title_side = boxed(&BoxStyle {
         row: true,
         gap: 8,
         align: Align::Center,
         fill: false,
         ..COLUMN
      })?;
      title_side.insert(&Node::create(PLAIN, &mana("CircleInformation"))?, None);
      title_side.insert(
         &words("View Arguments guide", 16, 400, "text-default")?,
         None,
      );
      opener.insert(&title_side, None);
      let chevron = Node::create(PLAIN, &mana("ChevronSmallRight"))?;
      opener.insert(&chevron, None);
      guide.insert(&opener, None);
      root.insert(&guide, None);

      let footer = Node::create(
         PLAIN,
         &Component::Row(Stack {
            gap:   Space::Sm,
            align: Align::Center,
            wrap:  false,
         }),
      )?;
      let cancel = Node::create(CANCEL, &button("Cancel", ButtonStyle::Secondary, false))?;
      footer.insert(&cancel, None);
      let save = Node::create(SAVE, &button("", ButtonStyle::Primary, true))?;
      footer.insert(&save, None);
      let (title, subtitle) = if edits {
         ("Edit Tag", "Edit your custom command.")
      } else {
         (
            "Create New Tag",
            "Create a new tag which will be registered as a slash command.",
         )
      };
      let mut editor = Self {
         old: initial.name,
         tag,
         notice,
         detected,
         guide,
         opener,
         chevron,
         save,
         warning: None,
         arguments: None,
         lines: None,
         _dialog: open_dialog(
            &Dialog {
               title:    title.to_owned(),
               subtitle: Some(subtitle.to_owned()),
               size:     DialogSize::Medium,
            },
            &root,
            Some(&footer),
         )?,
         _root: root,
         _footer: footer,
      };
      editor.draw(taken)?;
      Ok(editor)
   }

   pub fn name(&mut self, name: String, taken: impl Fn(&str) -> bool) -> Result<(), UiError> {
      self.tag.name = name;
      self.draw(taken)
   }

   pub fn message(&mut self, text: String, taken: impl Fn(&str) -> bool) -> Result<(), UiError> {
      self.tag.message = text;
      self.draw(taken)
   }

   pub fn toggle_guide(&mut self) -> Result<(), UiError> {
      let (new, icon) = if self.lines.is_none() {
         (Some(guide()?), "ChevronSmallDown")
      } else {
         (None, "ChevronSmallRight")
      };
      self.chevron.update(&mana(icon))?;
      self.opener.update_box(&header(new.is_some()))?;
      swap(&self.guide, &mut self.lines, new);
      Ok(())
   }

   /// The name the tag had and what it is now, none while it can't be saved.
   pub fn result(&self) -> Option<(String, Entry)> {
      let whole = !self.tag.name.is_empty() && !self.tag.message.is_empty() && !self.reserved();
      whole.then(|| (self.old.clone(), self.tag.clone()))
   }

   fn reserved(&self) -> bool {
      arguments(&self.tag.message)
         .iter()
         .any(|argument| argument.name == "ephemeral")
   }

   /// Draws what depends on what is typed.
   fn draw(&mut self, taken: impl Fn(&str) -> bool) -> Result<(), UiError> {
      let name = &self.tag.name;
      let text = if self.reserved() {
         Some(RESERVED.to_owned())
      } else if *name != self.old && taken(name) {
         Some(format!(
            "A tag with the name \"{name}\" already exists and will be overwritten."
         ))
      } else {
         None
      };
      let new = text.as_deref().map(warning).transpose()?;
      swap(&self.notice, &mut self.warning, new);

      let found = arguments(&self.tag.message);
      let new = if found.is_empty() {
         None
      } else {
         let around = boxed(&BoxStyle {
            margin: (12, 0),
            ..COLUMN
         })?;
         around.insert(&detected(&found)?, None);
         Some(around)
      };
      swap(&self.detected, &mut self.arguments, new);

      let label = if self.old.is_empty() {
         "Create"
      } else {
         "Save"
      };
      self.save.update(&button(
         label,
         ButtonStyle::Primary,
         self.result().is_none(),
      ))
   }
}
