//! The Upload Clip File dialog.

use std::cell::RefCell;

use sunbird_sdk::{
   ComposerOp,
   Surface,
};

use crate::{
   Details,
   claim,
   exports::sunbird::plugin::ui_handler::Event,
   queue,
   sunbird::plugin::{
      commands::File,
      files::open,
      host::{
         local_offset,
         now,
      },
      json::Value,
      log::{
         Level,
         write,
      },
      stores::{
         Cell,
         sql,
      },
      surfaces::call,
      types::Icon,
      ui::{
         Align,
         BoxStyle,
         Button,
         ButtonStyle,
         Checkbox,
         Component,
         Dialog,
         DialogSize,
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
         UiError,
         open_dialog,
         toast,
      },
   },
   timestamp,
   uuid_box,
};

const DIALOG: u32 = 10;
const PICK: u32 = 11;
const PARSE: u32 = 12;
const NAME: u32 = 13;
const TITLE: u32 = 14;
const PEOPLE: u32 = 15;
const CREATED: u32 = 16;
const MESSAGE: u32 = 17;
const APPLICATION: u32 = 18;
const SPOILER: u32 = 19;
const REMIX: u32 = 20;
const THUMBNAIL: u32 = 21;
const CANCEL: u32 = 22;
const UPLOAD: u32 = 23;
/// The first participant's button, the others after it.
const PERSON: u32 = 1000;

const DEFAULT_NAME: &str = "clip.mp4";
const MINUTE_MS: u64 = 60_000;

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

/// What a clip file says about itself.
#[derive(Default)]
struct Metadata {
   application:      Option<String>,
   application_name: Option<String>,
   users:            Vec<u64>,
}

struct Nodes {
   root:   Node,
   file:   Node,
   pick:   Node,
   name:   Node,
   title:  Node,
   people: Node,
   chosen: Node,
   chips:  Vec<Node>,
   game:   Node,
   checks: [(u32, Node); 4],
   notice: Option<Node>,
   cancel: Node,
   upload: Node,
}

struct Editor {
   serial:       u64,
   channel:      u64,
   file:         Option<File>,
   parse:        bool,
   name:         String,
   title:        String,
   friends:      Vec<(u64, String)>,
   participants: Vec<u64>,
   created:      String,
   message:      String,
   application:  String,
   spoiler:      bool,
   remix:        bool,
   thumbnail:    bool,
   uploading:    bool,
   /// What a try that failed was replying to, as the box no longer is.
   reply:        Option<u64>,
   nodes:        Nodes,
   _footer:      Node,
   _dialog:      Mounted,
}

thread_local! {
   static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
}

fn node(tag: u32, component: &Component) -> Result<Node, UiError> {
   Node::create(tag, component)
}

fn boxed(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(DIALOG, style)
}

fn words(text: &str, size: u32, weight: u32, color: &str) -> Label {
   Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   }
}

fn label(label: &Label) -> Result<Node, UiError> {
   Node::create_label(DIALOG, label)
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

/// A field under its heading.
fn section(title: &str) -> Result<Node, UiError> {
   let section = boxed(&COLUMN)?;
   section.insert(&label(&words(title, 14, 600, "header-secondary"))?, None);
   Ok(section)
}

fn input(tag: u32, initial: &str, placeholder: &str, multiline: bool) -> Result<Node, UiError> {
   node(
      tag,
      &Component::Input(Input {
         initial: initial.to_owned(),
         placeholder: placeholder.to_owned(),
         style: InputStyle::Plain,
         multiline,
      }),
   )
}

fn text_field(
   root: &Node,
   tag: u32,
   title: &str,
   initial: &str,
   placeholder: &str,
   multiline: bool,
) -> Result<Node, UiError> {
   let section = section(title)?;
   let input = input(tag, initial, placeholder, multiline)?;
   section.insert(&input, None);
   root.insert(&section, None);
   Ok(input)
}

const fn check_label(tag: u32) -> &'static str {
   match tag {
      PARSE => "Parse clip metadata from file",
      SPOILER => "Spoiler",
      REMIX => "Remix",
      _ => "Thumbnail",
   }
}

fn check(tag: u32, checked: bool) -> Checkbox {
   Checkbox {
      label: check_label(tag).to_owned(),
      checked,
   }
}

fn without_extension(name: &str) -> &str {
   match name.rfind('.') {
      Some(dot) if dot > 0 => &name[..dot],
      _ => name,
   }
}

/// `text`, like `2026-01-02T03:04`, in milliseconds since 1970 of the same
/// clock.
fn minutes_since_1970(text: &str) -> Option<u64> {
   let text = text.trim();
   let part = |from: usize, to: usize| -> Option<u64> {
      let digits = text.get(from..to)?;
      digits
         .bytes()
         .all(|digit| digit.is_ascii_digit())
         .then(|| digits.parse().ok())?
   };
   if !(text.len() == 16 || text.len() == 19) || !matches!(text.as_bytes()[10], b'T' | b' ') {
      return None;
   }
   let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
   let (hour, minute) = (part(11, 13)?, part(14, 16)?);
   let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
   let last = match month {
      2 if leap => 29,
      2 => 28,
      4 | 6 | 9 | 11 => 30,
      1..=12 => 31,
      _ => return None,
   };
   if year < 1970 || !(1..=last).contains(&day) || hour > 23 || minute > 59 {
      return None;
   }
   // Counted from March, so a leap day ends its year.
   let (year, month) = if month > 2 {
      (year, month - 3)
   } else {
      (year - 1, month + 9)
   };
   let days =
      year * 365 + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1 - 719_468;
   Some((days * 24 + hour) * 60 + minute)
}

fn offset_ms(at: u64) -> i64 {
   i64::from(local_offset(at).unwrap_or_default()) * 1000
}

/// The time picked, as Discord takes one.
fn created_at(text: &str) -> Option<String> {
   let local = minutes_since_1970(text)?.checked_mul(MINUTE_MS)?;
   let guess = local.saturating_add_signed(-offset_ms(local));
   // The offset at the time itself, which can differ from the one next to it.
   Some(timestamp(local.saturating_add_signed(-offset_ms(guess))))
}

fn cell(cell: Option<&Cell>) -> Option<String> {
   match cell? {
      Cell::Text(text) => Some(text.clone()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      _ => None,
   }
}

/// The account's friends without bots, by name.
async fn friends() -> Vec<(u64, String)> {
   let found = sql(
      "SELECT r.k, json_extract(CAST(u.v AS TEXT), '$.username'), json_extract(CAST(u.v AS TEXT), \
       '$.global_name') FROM relationships r JOIN users u ON u.k = r.k WHERE \
       json_extract(CAST(r.v AS TEXT), '$.type') = 1 AND NOT coalesce(json_extract(CAST(u.v AS \
       TEXT), '$.bot'), 0)"
         .to_owned(),
      Vec::new(),
   )
   .await;
   let rows = match found {
      Ok(rows) => rows.rows,
      Err(err) => {
         write(Level::Warn, &format!("reading friends: {err}"));
         return Vec::new();
      },
   };
   let mut friends = rows
      .iter()
      .filter_map(|row| {
         let username = cell(row.get(1))?;
         let label = match cell(row.get(2)).filter(|name| !name.is_empty()) {
            Some(name) => format!("{name} (@{username})"),
            None => username,
         };
         Some((cell(row.first())?.parse().ok()?, label))
      })
      .collect::<Vec<_>>();
   friends.sort_by_cached_key(|(_, label)| label.to_lowercase());
   friends
}

/// What Discord wrote after its box at the end of a clip.
fn metadata(bytes: &[u8]) -> Option<Metadata> {
   let json = Value::parse(std::str::from_utf8(uuid_box(bytes)?).ok()?)?;
   let clip = json.items().into_iter().next().unwrap_or(json);
   let text = |key: &str| {
      clip
         .get(key)
         .and_then(|value| value.text())
         .filter(|text| !text.is_empty())
   };
   Some(Metadata {
      application:      text("applicationId"),
      application_name: text("applicationName"),
      users:            clip
         .get("users")
         .map(|users| users.items())
         .unwrap_or_default()
         .iter()
         .filter_map(Value::unsigned)
         .collect(),
   })
}

/// The message the reply open in `channel`'s message box answers.
fn reply(channel: u64) -> Option<u64> {
   let answer = call(Surface::Composer.name(), ComposerOp::GetDraft.name(), "{}").ok()?;
   let draft = Value::parse(&answer)?;
   draft.get("channel")?.unsigned().filter(|&drawn| drawn == channel)?;
   draft
      .get("reply")?
      .get("message")?
      .unsigned()
}

impl Editor {
   fn open(serial: u64, channel: u64, friends: Vec<(u64, String)>) -> Result<Self, UiError> {
      let at = now();
      let created = timestamp(at.saturating_add_signed(offset_ms(at)))[..16].to_owned();
      let root = boxed(&BoxStyle { gap: 12, ..COLUMN })?;

      let files = section("File")?;
      let line = boxed(&BoxStyle {
         row: true,
         align: Align::Center,
         ..COLUMN
      })?;
      let pick = node(PICK, &button("Select File", ButtonStyle::Primary, false))?;
      line.insert(&pick, None);
      let file = label(&words("No file selected", 16, 400, "text-default"))?;
      line.insert(&file, None);
      files.insert(&line, None);
      let parse = Node::create_checkbox(PARSE, &check(PARSE, false))?;
      files.insert(&parse, None);
      root.insert(&files, None);

      let name = text_field(&root, NAME, "File name", DEFAULT_NAME, "my_clip.mp4", false)?;
      let title = text_field(&root, TITLE, "Title", "", "Epic Moment", false)?;

      let people_section = section("Participants")?;
      people_section.insert(
         &label(&words(
            "Only tag people who were present and have consented to being in this clip.",
            16,
            400,
            "text-default",
         ))?,
         None,
      );
      let people = Node::create_select(PEOPLE, &people_select(&friends, &[]))?;
      people_section.insert(&people, None);
      let chosen = boxed(&BoxStyle {
         row: true,
         wrap: true,
         ..COLUMN
      })?;
      people_section.insert(&chosen, None);
      root.insert(&people_section, None);

      text_field(
         &root,
         CREATED,
         "Created at",
         &created,
         "YYYY-MM-DDTHH:MM",
         false,
      )?;
      text_field(&root, MESSAGE, "Message", "", "Check out this clip!", true)?;
      let game = text_field(
         &root,
         APPLICATION,
         "Game/Application",
         "",
         "Custom application ID",
         false,
      )?;

      let marks = boxed(&COLUMN)?;
      let mark = |tag: u32| -> Result<(u32, Node), UiError> {
         let mark = Node::create_checkbox(tag, &check(tag, false))?;
         marks.insert(&mark, None);
         Ok((tag, mark))
      };
      let (spoiler, remix, thumbnail) = (mark(SPOILER)?, mark(REMIX)?, mark(THUMBNAIL)?);
      root.insert(&marks, None);

      let footer = node(
         DIALOG,
         &Component::Row(Stack {
            gap:   Space::Sm,
            align: Align::Center,
            wrap:  false,
         }),
      )?;
      let cancel = node(CANCEL, &button("Cancel", ButtonStyle::Secondary, false))?;
      let upload = node(UPLOAD, &button("Upload", ButtonStyle::Primary, true))?;
      footer.insert(&cancel, None);
      footer.insert(&upload, None);
      let dialog = open_dialog(
         &Dialog {
            title:    "Upload Clip File".to_owned(),
            subtitle: None,
            size:     DialogSize::Medium,
         },
         &root,
         Some(&footer),
      )?;
      Ok(Self {
         serial,
         channel,
         file: None,
         parse: false,
         name: DEFAULT_NAME.to_owned(),
         title: String::new(),
         friends,
         participants: Vec::new(),
         created,
         message: String::new(),
         application: String::new(),
         spoiler: false,
         remix: false,
         thumbnail: false,
         uploading: false,
         reply: None,
         nodes: Nodes {
            root,
            file,
            pick,
            name,
            title,
            people,
            chosen,
            chips: Vec::new(),
            game,
            checks: [(PARSE, parse), spoiler, remix, thumbnail],
            notice: None,
            cancel,
            upload,
         },
         _footer: footer,
         _dialog: dialog,
      })
   }

   fn can_upload(&self) -> bool {
      !self.uploading
         && self.file.is_some()
         && !self.name.trim().is_empty()
         && !self.title.trim().is_empty()
         && created_at(&self.created).is_some()
   }

   /// Follows what was typed or picked with the buttons and the notice.
   fn draw(&mut self) {
      let nodes = &mut self.nodes;
      let _ = nodes
         .pick
         .update(&button("Select File", ButtonStyle::Primary, self.uploading));
      let _ = nodes
         .cancel
         .update(&button("Cancel", ButtonStyle::Secondary, self.uploading));
      let wrong = !self.created.is_empty() && created_at(&self.created).is_none();
      match (&nodes.notice, wrong) {
         (Some(notice), false) => {
            nodes.root.remove(notice);
            nodes.notice = None;
         },
         (None, true) => {
            if let Ok(notice) = notice("Created at must be a valid date.") {
               nodes.root.insert(&notice, None);
               nodes.notice = Some(notice);
            }
         },
         _ => {},
      }
      let text = if self.uploading {
         "Uploading"
      } else {
         "Upload"
      };
      let _ = self
         .nodes
         .upload
         .update(&button(text, ButtonStyle::Primary, !self.can_upload()));
   }

   fn draw_people(&mut self) {
      let _ = self
         .nodes
         .people
         .update_select(&people_select(&self.friends, &self.participants));
      for chip in self.nodes.chips.drain(..) {
         self.nodes.chosen.remove(&chip);
      }
      for (tag, person) in (PERSON..).zip(&self.participants) {
         let name = self
            .friends
            .iter()
            .find(|(id, _)| id == person)
            .map_or_else(|| person.to_string(), |(_, name)| name.clone());
         let chip = node(
            tag,
            &Component::Button(Button {
               label:    name,
               icon:     Some(Icon::Mana("XSmall".to_owned())),
               style:    ButtonStyle::Pill,
               active:   false,
               disabled: false,
            }),
         );
         if let Ok(chip) = chip {
            self.nodes.chosen.insert(&chip, None);
            self.nodes.chips.push(chip);
         }
      }
   }

   fn take(&mut self, file: File) {
      let found = if self.parse {
         metadata(&file.bytes)
      } else {
         None
      }
      .unwrap_or_default();
      if self.name == DEFAULT_NAME {
         self.name.clone_from(&file.filename);
         self.nodes.name.set_input(&self.name);
      }
      if let Some(name) = found.application_name {
         self.title = name;
      } else if self.title.is_empty() {
         without_extension(&file.filename).clone_into(&mut self.title);
      }
      self.nodes.title.set_input(&self.title);
      if self.participants.is_empty() && !found.users.is_empty() {
         self.participants = found.users;
         self.draw_people();
      }
      if let Some(application) = found.application
         && self.application.is_empty()
      {
         self.application = application;
         self.nodes.game.set_input(&self.application);
      }
      let _ = self
         .nodes
         .file
         .update_label(&words(&file.filename, 16, 400, "text-default"));
      self.file = Some(file);
      self.draw();
   }

   fn set_check(&mut self, tag: u32, on: bool) {
      let value = match tag {
         PARSE => &mut self.parse,
         SPOILER => &mut self.spoiler,
         REMIX => &mut self.remix,
         _ => &mut self.thumbnail,
      };
      if !self.uploading {
         *value = on;
      }
      let on = *value;
      if let Some((_, node)) = self.nodes.checks.iter().find(|(check, _)| *check == tag) {
         let _ = node.update_checkbox(&check(tag, on));
      }
   }

   /// Hands the clip over to be sent.
   fn submit(&mut self) {
      if !self.can_upload() {
         return;
      }
      let (Some(created_at), Some(file)) = (created_at(&self.created), self.file.as_ref()) else {
         return;
      };
      let me = match claim() {
         Ok(me) => me,
         Err(why) => {
            toast(&why);
            return;
         },
      };
      let open = reply(self.channel);
      let application = self.application.trim();
      let details = Details {
         serial: self.serial,
         message: self.message.clone(),
         spoiler: self.spoiler,
         remix: self.remix,
         thumbnail: self.thumbnail,
         created_at,
         participants: self.participants.iter().map(u64::to_string).collect(),
         application: (!application.is_empty()).then(|| application.to_owned()),
         reply: open.or(self.reply),
      };
      self.reply = details.reply;
      if open.is_some() {
         // Clients before loader 2026.12.25.1200 leave it open.
         let _ = call(
            Surface::Composer.name(),
            ComposerOp::SetReply.name(),
            r#"{"open":false}"#,
         );
      }
      // Kept here too, for another try when this one fails.
      let file = File {
         filename:     self.name.trim().to_owned(),
         content_type: file.content_type.clone(),
         bytes:        file.bytes.clone(),
      };
      queue(
         file,
         self.title.trim().to_owned(),
         self.channel,
         me,
         details,
      );
      self.uploading = true;
      self.draw();
   }
}

fn people_select(friends: &[(u64, String)], chosen: &[u64]) -> Select {
   // The dropdown has no words of its own for nothing picked.
   let first = SelectEntry {
      value: String::new(),
      label: "Select friends".to_owned(),
   };
   Select {
      entries:  std::iter::once(first)
         .chain(
            friends
               .iter()
               .filter(|(id, _)| !chosen.contains(id))
               .map(|(id, name)| {
                  SelectEntry {
                     value: id.to_string(),
                     label: name.clone(),
                  }
               }),
         )
         .collect(),
      selected: Some(String::new()),
   }
}

fn notice(text: &str) -> Result<Node, UiError> {
   let notice = boxed(&BoxStyle {
      padding: (12, 8),
      background: Some("background-feedback-critical".to_owned()),
      radius: 8,
      ..COLUMN
   })?;
   notice.insert(
      &label(&words(text, 14, 400, "text-feedback-critical"))?,
      None,
   );
   Ok(notice)
}

pub async fn show(channel: u64) {
   let friends = friends().await;
   // The old dialog goes before the new one, whose events have its tags.
   let serial = EDITOR
      .take()
      .map_or(1, |editor| editor.serial + 1)
      .max(now());
   match Editor::open(serial, channel, friends) {
      Ok(editor) => EDITOR.set(Some(editor)),
      Err(err) => {
         write(Level::Warn, &format!("no clip dialog: {}", err.name()));
         toast("Couldn't open the clip dialog");
      },
   }
}

/// Whether the dialog that sent `serial` was closed, which ends its upload.
pub fn closed(serial: u64) -> bool {
   EDITOR.with_borrow(|editor| editor.as_ref().is_none_or(|editor| editor.serial != serial))
}

/// Closes the dialog once its clip is out, or lets the user try again.
pub fn finish(serial: u64, sent: bool) {
   if closed(serial) {
      return;
   }
   if sent {
      drop(EDITOR.take());
      return;
   }
   with(|editor| {
      editor.uploading = false;
      editor.draw();
   });
}

fn with(change: impl FnOnce(&mut Editor)) {
   EDITOR.with_borrow_mut(|editor| {
      if let Some(editor) = editor {
         change(editor);
      }
   });
}

async fn pick() {
   let Some(serial) = EDITOR.with_borrow(|editor| {
      editor
         .as_ref()
         .filter(|editor| !editor.uploading)
         .map(|editor| editor.serial)
   }) else {
      return;
   };
   let extensions = ["mp4".to_owned(), "m4v".to_owned()];
   match open("Select clip file".to_owned(), extensions.to_vec()).await {
      Ok(Some(picked)) if !closed(serial) => {
         with(|editor| {
            if !editor.uploading {
               editor.take(File {
                  filename:     picked.name,
                  content_type: crate::MP4.to_owned(),
                  bytes:        picked.bytes,
               });
            }
         });
      },
      Ok(_) => {},
      Err(why) => {
         write(Level::Warn, &format!("reading the clip: {why}"));
         toast("Couldn't read the selected file.");
      },
   }
}

pub async fn event(tag: u32, event: Event) {
   match (tag, event) {
      (PICK, Event::Press) => pick().await,
      (DIALOG, Event::Dismissed) => drop(EDITOR.take()),
      (CANCEL, Event::Press) => {
         if EDITOR.with_borrow(|editor| editor.as_ref().is_some_and(|editor| !editor.uploading)) {
            drop(EDITOR.take());
         }
      },
      (UPLOAD, Event::Press) => with(Editor::submit),
      (PARSE | SPOILER | REMIX | THUMBNAIL, Event::Toggled(on)) => {
         with(|editor| editor.set_check(tag, on));
      },
      (PEOPLE, Event::Input(person)) => {
         with(|editor| {
            if let Ok(person) = person.parse()
               && !editor.uploading
               && !editor.participants.contains(&person)
            {
               editor.participants.push(person);
            }
            editor.draw_people();
         });
      },
      (PERSON.., Event::Press) => {
         with(|editor| {
            let at = (tag - PERSON) as usize;
            if !editor.uploading && at < editor.participants.len() {
               editor.participants.remove(at);
               editor.draw_people();
            }
         });
      },
      (_, Event::Input(text)) => {
         with(|editor| {
            match tag {
               NAME => editor.name = text,
               TITLE => editor.title = text,
               CREATED => editor.created = text,
               MESSAGE => editor.message = text,
               APPLICATION => editor.application = text,
               _ => return,
            }
            editor.draw();
         });
      },
      _ => {},
   }
}
