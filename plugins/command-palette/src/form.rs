//! The pages with fields to fill in.

use crate::{
   ATTACH,
   CHOICE,
   FIELD_PICKER,
   FIELD_TEXT,
   FIELD_WORDS,
   REMOVE,
   SUGGESTION,
   commands::{
      KINDS,
      Page,
      ROUTES,
   },
   data::{
      self,
      Person,
   },
   look::{
      BOX,
      BRIGHT,
      Drawn,
      ELEVATED,
      HAIRLINE,
      LINE,
      MUTED,
      RAISED,
      SELECTION,
      SOFT,
      Slot,
      TEXT,
      around,
      boxed,
      follow,
      glyph,
      hovered,
      input,
      label,
      line,
      scrolled,
      some,
   },
   rank,
   store::{
      Custom,
      Kind,
   },
   sunbird::plugin::{
      files::{
         PickedFile,
         show_picture,
      },
      host::{
         current_user,
         now,
      },
      ui::{
         BoxStyle,
         Component,
         Image,
         Node,
         UiError,
      },
   },
};

/// How many suggestions show without scrolling.
const SHOWN: usize = 5;
/// How soon after Enter a line break is that key's.
const ENTER_MS: u64 = 300;
const PREVIEW_WIDTH: u32 = 620;
const PREVIEW_HEIGHT: u32 = 220;

enum About {
   Dm,
   Custom(Option<Custom>),
   Alias { command: String, title: String },
}

/// One thing a picker suggests.
#[derive(Clone)]
struct Choice {
   value: String,
   label: String,
   image: Option<String>,
}

/// A file with the address it is drawn from, when it is a picture.
struct Attached {
   file:    PickedFile,
   picture: Option<(String, u32, u32)>,
}

pub struct Form {
   about:     About,
   /// The one-line field: a command's name or address, or an alias.
   name:      String,
   url:       String,
   kind:      Kind,
   /// The field with several lines, and what it held before a line break.
   text:      String,
   before:    Option<(String, u64)>,
   typed:     String,
   picked:    Option<Choice>,
   picking:   bool,
   highlight: usize,
   first:     usize,
   options:   Vec<Choice>,
   files:     Vec<Attached>,
   me:        Option<Person>,
   pub busy:  bool,
   picker:    Option<Node>,
   words:     Option<Node>,
   icon:      Slot,
   list:      Slot,
   extra:     Slot,
   error:     Slot,
   pub body:  Slot,
}

/// What a filled in form asks for.
pub enum Filled {
   Dm {
      user:    u64,
      name:    String,
      content: String,
      files:   Vec<PickedFile>,
   },
   Custom(Option<String>, String, Kind, String),
   Alias(String, String),
}

/// Whether `text` is an address, as `new URL` takes one.
fn is_url(text: &str) -> bool {
   let Some((scheme, rest)) = text.trim().split_once(':') else {
      return false;
   };
   let letters = |letter: char| letter.is_ascii_alphanumeric() || "+-.".contains(letter);
   scheme.starts_with(|letter: char| letter.is_ascii_alphabetic())
      && scheme.chars().all(letters)
      && (!matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
         || rest
            .trim_start_matches('/')
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|host| !host.is_empty() && !host.contains(char::is_whitespace)))
}

/// The size a picture says it has.
fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
   let big = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
   let pair = |at: usize| {
      Some(u32::from(u16::from_be_bytes(
         bytes.get(at..at + 2)?.try_into().ok()?,
      )))
   };
   if bytes.starts_with(b"\x89PNG") {
      return Some((big(16)?, big(20)?));
   }
   if bytes.starts_with(b"GIF8") {
      let small = |at: usize| {
         Some(u32::from(u16::from_le_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
         )))
      };
      return Some((small(6)?, small(8)?));
   }
   if !bytes.starts_with(b"\xff\xd8") {
      return None;
   }
   let mut at = 2;
   loop {
      let marker = *bytes.get(at + 1)?;
      if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
         return Some((pair(at + 7)?, pair(at + 5)?));
      }
      at += 2 + usize::try_from(pair(at + 2)?).ok()?;
   }
}

fn attach(file: PickedFile) -> Attached {
   let picture = dimensions(&file.bytes)
      .filter(|(width, height)| *width > 0 && *height > 0)
      .and_then(|(width, height)| {
         let shrink = (f64::from(PREVIEW_WIDTH) / f64::from(width))
            .min(f64::from(PREVIEW_HEIGHT) / f64::from(height))
            .min(1.0);
         let sized = |side: u32| (f64::from(side) * shrink).round().max(1.0) as u32;
         Some((show_picture(&file.bytes).ok()?, sized(width), sized(height)))
      });
   Attached { file, picture }
}

fn field(title: &str, nodes: &[Node]) -> Drawn {
   let field = around(&BoxStyle { gap: 7, ..BOX }, &[label(
      title, 12, 600, MUTED,
   )?])?;
   for node in nodes {
      field.insert(node, None);
   }
   Ok(field)
}

impl Form {
   pub async fn open(page: &Page, alias: String) -> Option<Self> {
      let (about, options) = match page {
         Page::SendDm => {
            let options = data::friends()
               .await
               .into_iter()
               .map(|person| {
                  Choice {
                     value: person.id.to_string(),
                     label: person.name,
                     image: Some(person.picture),
                  }
               })
               .collect();
            (About::Dm, options)
         },
         Page::Custom(custom) => {
            let options = ROUTES
               .iter()
               .map(|route| {
                  Choice {
                     value: route.route.to_owned(),
                     label: route.label.to_owned(),
                     image: None,
                  }
               })
               .collect();
            (About::Custom(custom.clone()), options)
         },
         Page::Alias { command, title } => {
            (
               About::Alias {
                  command: command.clone(),
                  title:   title.clone(),
               },
               Vec::new(),
            )
         },
         _ => return None,
      };
      let me = match (&about, current_user()) {
         (About::Dm, Some(me)) => data::user(me).await,
         _ => None,
      };
      Self::new(about, options, me, alias).ok()
   }

   fn new(
      about: About,
      options: Vec<Choice>,
      me: Option<Person>,
      alias: String,
   ) -> Result<Self, UiError> {
      let mut form = Self {
         name: String::new(),
         url: String::new(),
         kind: Kind::Url,
         text: String::new(),
         before: None,
         typed: String::new(),
         picked: None,
         picking: true,
         highlight: 0,
         first: 0,
         options,
         files: Vec::new(),
         me,
         busy: false,
         picker: None,
         words: None,
         icon: icon_slot()?,
         list: Slot::new()?,
         extra: Slot::new()?,
         error: Slot::new()?,
         body: Slot::new()?,
         about,
      };
      match &form.about {
         About::Custom(Some(custom)) => {
            form.name.clone_from(&custom.name);
            form.kind = custom.kind;
            let value = custom.value.clone();
            match custom.kind {
               Kind::Url => form.url = value,
               Kind::Settings => {
                  form.picked = form
                     .options
                     .iter()
                     .find(|option| option.value == value)
                     .cloned();
                  form.typed = form
                     .picked
                     .as_ref()
                     .map_or(value, |option| option.label.clone());
                  form.picking = form.picked.is_none();
               },
               Kind::Message => form.text = value,
            }
         },
         About::Alias { .. } => form.name = alias,
         _ => {},
      }
      form.draw(true)?;
      Ok(form)
   }

   pub const fn submit_label(&self) -> &'static str {
      match self.about {
         About::Dm => "Send DM",
         About::Custom(None) => "Create Command",
         About::Custom(Some(_)) => "Save Command",
         About::Alias { .. } => "Save Alias",
      }
   }

   /// Draws the fields that show, with the cursor in the first with `focus`.
   fn draw(&mut self, focus: bool) -> Result<(), UiError> {
      let body = boxed(&BoxStyle {
         gap: 16,
         padding: (18, 18),
         ..BOX
      })?;
      self.picker = None;
      self.words = None;
      self.icon = icon_slot()?;
      self.list = Slot::new()?;
      self.extra = Slot::new()?;
      let single = |title: &str, text: &str, placeholder: &str| {
         let words = input(FIELD_TEXT, text, placeholder, false)?;
         if focus {
            let _ = words.focus_input();
         }
         field(title, &[words])
      };
      let title = match &self.about {
         About::Dm => None,
         About::Alias { title, .. } => {
            Some((format!("Alias for {title}"), "Leave empty to remove"))
         },
         About::Custom(_) => Some(("Name".to_owned(), "Command name")),
      };
      if let Some((title, placeholder)) = &title {
         body.insert(&single(title, &self.name, placeholder)?, None);
      } else {
         self.draw_picker(&body, "Recipient", "Search friends...", focus)?;
         self.draw_words(&body, "Message", "Message content")?;
         self.draw_extra()?;
         body.insert(&self.extra.place, None);
      }
      if matches!(self.about, About::Custom(_)) {
         let chips = boxed(&BoxStyle {
            gap: 6,
            wrap: true,
            ..LINE
         })?;
         for (index, (kind, title, icon)) in (0..).zip(KINDS) {
            chips.insert(&chip(CHOICE + index, title, icon, kind == self.kind)?, None);
         }
         body.insert(&field("Action", &[chips])?, None);
         match self.kind {
            Kind::Url => {
               let url = input(FIELD_WORDS, &self.url, "https://example.com", false)?;
               body.insert(&field("URL", &[url])?, None);
            },
            Kind::Settings => {
               self.draw_picker(&body, "Settings page", "Search settings pages...", false)?;
            },
            Kind::Message => {
               self.draw_words(&body, "Text", "Text to insert into the chat box")?;
            },
         }
      }
      body.insert(&self.error.place, None);
      self.body.put(Some(body));
      Ok(())
   }

   fn draw_words(&mut self, body: &Node, title: &str, placeholder: &str) -> Result<(), UiError> {
      let words = input(FIELD_WORDS, &self.text, placeholder, true)?;
      if matches!(self.about, About::Dm) {
         let _ = words.set_link_paste(true);
      }
      let around = field(title, &[])?;
      around.insert(&words, None);
      body.insert(&around, None);
      self.words = Some(words);
      Ok(())
   }

   fn draw_picker(
      &mut self,
      body: &Node,
      title: &str,
      placeholder: &str,
      focus: bool,
   ) -> Result<(), UiError> {
      let picker = input(FIELD_PICKER, &self.typed, placeholder, false)?;
      if focus {
         let _ = picker.focus_input();
      }
      let row = boxed(&LINE)?;
      row.insert(&self.icon.place, None);
      row.insert(&picker, None);
      let around = field(title, &[row])?;
      around.insert(&self.list.place, None);
      body.insert(&around, None);
      self.picker = Some(picker);
      self.draw_icon()?;
      self.draw_list()
   }

   /// The picture of the one picked, before its name.
   fn draw_icon(&mut self) -> Result<(), UiError> {
      let node = match self
         .picked
         .as_ref()
         .and_then(|picked| picked.image.as_ref())
      {
         Some(image) => {
            Some(around(
               &BoxStyle {
                  fill: false,
                  padding: (4, 0),
                  ..BOX
               },
               &[Node::create_avatar(0, image, 18)?],
            )?)
         },
         None => None,
      };
      self.icon.put(node);
      Ok(())
   }

   fn suggestions(&self) -> Vec<Choice> {
      if !self.picking || self.picker.is_none() {
         return Vec::new();
      }
      let mut found = rank::filter(&self.typed, self.options.clone(), |query, option| {
         rank::fuzzy(query, &option.label)
      });
      if matches!(self.about, About::Custom(_)) {
         found.truncate(6);
      }
      found
   }

   fn draw_list(&mut self) -> Result<(), UiError> {
      let found = self.suggestions();
      self.highlight = self.highlight.min(found.len().saturating_sub(1));
      if found.is_empty() {
         self.list.put(None);
         return Ok(());
      }
      self.first = follow(self.first, self.highlight, SHOWN).min(self.highlight);
      let rows = boxed(&BOX)?;
      for (index, option) in found.iter().enumerate().skip(self.first).take(100) {
         let chosen = index == self.highlight;
         let row = Node::create_box(SUGGESTION + index as u32, &BoxStyle {
            gap: 9,
            height: Some(34),
            padding: (8, 0),
            background: chosen.then(|| SELECTION.to_owned()),
            radius: 7,
            hover: hovered(SELECTION),
            pressable: true,
            ..LINE
         })?;
         if let Some(image) = &option.image {
            row.insert(&Node::create_avatar(0, image, 18)?, None);
         }
         row.insert(
            &line(&option.label, 13, 400, if chosen { BRIGHT } else { TEXT })?,
            None,
         );
         rows.insert(&row, None);
      }
      let list = boxed(&BoxStyle {
         padding: (4, 4),
         background: some(ELEVATED),
         border: some(HAIRLINE),
         border_width: 1,
         radius: 10,
         ..BOX
      })?;
      list.insert(&scrolled(&rows, 172)?, None);
      self.list.put(Some(list));
      Ok(())
   }

   /// The files of a message, and how it will look.
   fn draw_extra(&mut self) -> Result<(), UiError> {
      let extra = boxed(&BoxStyle { gap: 8, ..BOX })?;
      let row = around(&LINE, &[])?;
      let add = Node::create_box(ATTACH, &BoxStyle {
         fill: false,
         padding: (11, 7),
         background: some(RAISED),
         border: some(HAIRLINE),
         border_width: 1,
         radius: 9,
         pressable: true,
         ..LINE
      })?;
      add.insert(&label("Add file", 13, 400, TEXT)?, None);
      row.insert(&add, None);
      extra.insert(&row, None);
      if !self.files.is_empty() {
         let files = boxed(&BoxStyle {
            gap: 6,
            wrap: true,
            ..LINE
         })?;
         for (index, attached) in (0..).zip(&self.files) {
            let remove = Node::create_box(REMOVE + index, &BoxStyle {
               fill: false,
               pressable: true,
               ..LINE
            })?;
            remove.insert(&label("Remove", 12, 400, "text-link")?, None);
            files.insert(
               &around(
                  &BoxStyle {
                     gap: 8,
                     fill: false,
                     padding: (9, 5),
                     background: some(ELEVATED),
                     border: some(HAIRLINE),
                     border_width: 1,
                     radius: 8,
                     ..LINE
                  },
                  &[label(&attached.file.name, 12, 400, MUTED)?, remove],
               )?,
               None,
            );
         }
         extra.insert(&files, None);
      }
      if !self.text.trim().is_empty() || !self.files.is_empty() {
         extra.insert(&self.preview()?, None);
      }
      self.extra.put(Some(extra));
      Ok(())
   }

   fn preview(&self) -> Drawn {
      let body = boxed(&BoxStyle {
         gap: 8,
         padding: (11, 10),
         background: some(ELEVATED),
         border: some(HAIRLINE),
         border_width: 1,
         radius: 9,
         ..BOX
      })?;
      if !self.text.trim().is_empty() {
         let message = boxed(&BOX)?;
         if let Some(me) = &self.me {
            message.insert(&label(&me.name, 16, 500, "text-strong")?, None);
         }
         message.insert(&Node::create_message_text(0, &self.text, None, None)?, None);
         let row = boxed(&BoxStyle {
            row: true,
            gap: 16,
            ..BOX
         })?;
         if let Some(me) = &self.me {
            row.insert(&Node::create_avatar(0, &me.picture, 40)?, None);
         }
         row.insert(&message, None);
         body.insert(&row, None);
      }
      for attached in &self.files {
         let node = if let Some((url, width, height)) = &attached.picture {
            Node::create(
               0,
               &Component::Image(Image {
                  url:    url.clone(),
                  width:  *width,
                  height: *height,
               }),
            )?
         } else {
            around(
               &BoxStyle {
                  fill: false,
                  padding: (10, 8),
                  background: some(RAISED),
                  border: some(HAIRLINE),
                  border_width: 1,
                  radius: 8,
                  ..LINE
               },
               &[label(&attached.file.name, 13, 400, TEXT)?],
            )?
         };
         body.insert(&around(&LINE, &[node])?, None);
      }
      around(&BoxStyle { gap: 6, ..BOX }, &[
         label("Preview", 11, 600, MUTED)?,
         body,
      ])
   }

   pub fn fail(&mut self, error: Option<&str>) -> Result<(), UiError> {
      let node = match error {
         Some(error) => {
            Some(around(
               &BoxStyle {
                  padding: (11, 9),
                  border: some("text-danger"),
                  border_width: 1,
                  radius: 9,
                  ..BOX
               },
               &[label(error, 13, 400, "text-danger")?],
            )?)
         },
         None => None,
      };
      self.error.put(node);
      Ok(())
   }

   pub fn typed(&mut self, tag: u32, value: String) -> Result<(), UiError> {
      match tag {
         FIELD_TEXT => self.name = value,
         FIELD_PICKER => {
            self.typed = value;
            self.picked = None;
            self.picking = true;
            self.highlight = 0;
            self.first = 0;
            self.draw_icon()?;
            self.draw_list()?;
         },
         _ if matches!(self.about, About::Custom(_)) && self.kind == Kind::Url => {
            self.url = value;
         },
         _ => {
            self.picking = false;
            self.draw_list()?;
            if value.len() == self.text.len() + 1
               && value.matches('\n').count() == self.text.matches('\n').count() + 1
            {
               self.before = Some((self.text.clone(), now()));
            }
            self.text = value;
            if matches!(self.about, About::Dm) {
               self.draw_extra()?;
            }
         },
      }
      self.fail(None)
   }

   /// Moves in the suggestions, and whether there are any.
   pub fn step(&mut self, down: bool) -> Result<bool, UiError> {
      let found = self.suggestions().len();
      if found == 0 {
         return Ok(false);
      }
      self.highlight = if down {
         (self.highlight + 1).min(found - 1)
      } else {
         self.highlight.saturating_sub(1)
      };
      self.draw_list()?;
      Ok(true)
   }

   /// Takes suggestion `index`, else the highlighted one, and whether there
   /// was one.
   pub fn choose(&mut self, index: Option<usize>) -> Result<bool, UiError> {
      let Some(option) = self
         .suggestions()
         .into_iter()
         .nth(index.unwrap_or(self.highlight))
      else {
         return Ok(false);
      };
      self.typed.clone_from(&option.label);
      if let Some(picker) = &self.picker {
         picker.set_input(&option.label);
      }
      self.picked = Some(option);
      self.picking = false;
      self.draw_icon()?;
      self.draw_list()?;
      self.fail(None)?;
      Ok(true)
   }

   pub fn choose_kind(&mut self, index: usize) -> Result<(), UiError> {
      if let Some((kind, ..)) = KINDS.get(index) {
         self.kind = *kind;
         self.fail(None)?;
         self.draw(false)?;
      }
      Ok(())
   }

   pub fn add(&mut self, file: PickedFile) -> Result<(), UiError> {
      self.files.push(attach(file));
      self.fail(None)?;
      self.draw_extra()
   }

   pub fn remove(&mut self, index: usize) -> Result<(), UiError> {
      if index < self.files.len() {
         self.files.remove(index);
      }
      self.fail(None)?;
      self.draw_extra()
   }

   /// Takes back the line break that the Enter which submits typed.
   pub fn undo_break(&mut self) {
      if let Some((text, at)) = self.before.take()
         && now().saturating_sub(at) < ENTER_MS
      {
         if let Some(words) = &self.words {
            words.set_input(&text);
         }
         self.text = text;
      }
   }

   /// What the form asks for, else what is wrong with it.
   pub fn fill(&self) -> Result<Filled, &'static str> {
      match &self.about {
         About::Dm => {
            let user = self
               .picked
               .as_ref()
               .and_then(|person| Some((person.value.parse().ok()?, person.label.clone())));
            let Some((user, name)) = user else {
               return Err("Pick a recipient from the suggestions.");
            };
            if self.text.trim().is_empty() && self.files.is_empty() {
               return Err("Add a message or a file.");
            }
            Ok(Filled::Dm {
               user,
               name,
               content: self.text.clone(),
               files: self
                  .files
                  .iter()
                  .map(|attached| attached.file.clone())
                  .collect(),
            })
         },
         About::Alias { command, .. } => Ok(Filled::Alias(command.clone(), self.name.clone())),
         About::Custom(existing) => {
            let name = self.name.trim();
            if name.is_empty() {
               return Err("Name is required.");
            }
            let value = match self.kind {
               Kind::Url if !is_url(&self.url) => return Err("Enter a valid URL."),
               Kind::Url => self.url.trim().to_owned(),
               Kind::Settings => {
                  self
                     .picked
                     .as_ref()
                     .ok_or("Pick a settings page from the suggestions.")?
                     .value
                     .clone()
               },
               Kind::Message if self.text.trim().is_empty() => return Err("Text is required."),
               Kind::Message => self.text.clone(),
            };
            Ok(Filled::Custom(
               existing.as_ref().map(|custom| custom.id.clone()),
               name.to_owned(),
               self.kind,
               value,
            ))
         },
      }
   }
}

fn icon_slot() -> Result<Slot, UiError> {
   Slot::styled(&BoxStyle { fill: false, ..BOX })
}

fn chip(tag: u32, title: &str, icon: crate::icons::Glyph, chosen: bool) -> Drawn {
   let chip = Node::create_box(tag, &BoxStyle {
      gap: 7,
      fill: false,
      padding: (11, 7),
      background: some(if chosen { SELECTION } else { RAISED }),
      border: some(if chosen { "#ffffff38" } else { HAIRLINE }),
      border_width: 1,
      radius: 9,
      hover: hovered(if chosen { SELECTION } else { SOFT }),
      pressable: true,
      ..LINE
   })?;
   chip.insert(&glyph(icon, MUTED)?, None);
   chip.insert(
      &label(title, 13, 450, if chosen { BRIGHT } else { TEXT })?,
      None,
   );
   Ok(chip)
}
