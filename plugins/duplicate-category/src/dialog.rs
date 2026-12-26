//! The Create Category dialog.

use crate::{
   Hook,
   NAME_MAX,
   trim,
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
         Toggle,
         UiError,
         open_dialog,
      },
   },
};

const COPY_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24"><path d="M3 16a1 1 0 0 1-1-1v-5a8 8 0 0 1 8-8h5a1 1 0 0 1 1 1v.5a.5.5 0 0 1-.5.5H10a6 6 0 0 0-6 6v5.5a.5.5 0 0 1-.5.5H3Z"/><path d="M6 18a4 4 0 0 0 4 4h8a4 4 0 0 0 4-4v-4h-3a5 5 0 0 1-5-5V6h-4a4 4 0 0 0-4 4v8Z"/><path d="M21.73 12a3 3 0 0 0-.6-.88l-4.25-4.24a3 3 0 0 0-.88-.61V9a3 3 0 0 0 3 3h2.73Z"/></svg>"#;

/// `header-primary` in the dark theme, as an icon takes no theme variable.
const ICON_COLOR: u32 = 0x00F2_F3F5;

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

pub struct Editor {
   pub serial: u64,
   category:   u64,
   name:       String,
   copy:       bool,
   saving:     bool,
   root:       Node,
   input:      Node,
   toggle:     Node,
   cancel:     Node,
   create:     Node,
   error:      Option<Node>,
   _footer:    Node,
   _dialog:    Mounted,
}

fn node(tag: Hook, component: &Component) -> Result<Node, UiError> {
   Node::create(tag.into(), component)
}

fn boxed(tag: Hook, style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(tag.into(), style)
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(Hook::Dialog.into(), &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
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

fn cancel(saving: bool) -> Component {
   button("Cancel", ButtonStyle::Secondary, saving)
}

fn create(disabled: bool) -> Component {
   button("Create Category", ButtonStyle::Primary, disabled)
}

fn switch(on: bool) -> Component {
   Component::Toggle(Toggle {
      label: String::new(),
      on,
   })
}

/// The first [`NAME_MAX`] UTF-16 units of `text`, as an input's `maxLength`
/// counts them, `None` when it has no more.
fn cut(text: &str) -> Option<&str> {
   let mut units = 0;
   text
      .char_indices()
      .find(|(_, letter)| {
         units += letter.len_utf16();
         units > NAME_MAX
      })
      .map(|(at, _)| &text[..at])
}

impl Editor {
   pub fn open(serial: u64, category: u64, name: &str) -> Result<Self, UiError> {
      let root = boxed(Hook::Dialog, &COLUMN)?;
      let field = boxed(Hook::Dialog, &BoxStyle { gap: 8, ..COLUMN })?;
      field.insert(&label("Category Name", 14, 600, "header-secondary")?, None);
      let input = node(
         Hook::Name,
         &Component::Input(Input {
            initial:     name.to_owned(),
            placeholder: "New Category".to_owned(),
            style:       InputStyle::Plain,
            multiline:   false,
         }),
      )?;
      field.insert(&input, None);
      let _ = input.focus_input();
      root.insert(&field, None);

      let permissions = boxed(Hook::Dialog, &BoxStyle {
         gap: 8,
         margin: (16, 0),
         ..COLUMN
      })?;
      let line = boxed(Hook::Dialog, &BoxStyle {
         row: true,
         align: Align::Center,
         justify: Justify::Between,
         height: Some(24),
         ..COLUMN
      })?;
      let words = boxed(Hook::Copy, &BoxStyle {
         row: true,
         gap: 8,
         align: Align::Center,
         fill: false,
         height: Some(24),
         pressable: true,
         ..COLUMN
      })?;
      let icon = node(
         Hook::Dialog,
         &Component::Icon(Icon::Svg(COPY_ICON.to_owned())),
      )?;
      // A color of its own also makes it 16 pixels wide.
      let _ = icon.set_active_color(Some(ICON_COLOR));
      words.insert(&icon, None);
      words.insert(&label("Copy Permissions", 16, 600, "header-primary")?, None);
      line.insert(&words, None);
      let toggle = node(Hook::Copy, &switch(true))?;
      line.insert(&toggle, None);
      permissions.insert(&line, None);
      permissions.insert(
         &label(
            "Copy the original category's permissions to the new category. Turn this off to use \
             the server's default permissions.",
            14,
            400,
            "text-muted",
         )?,
         None,
      );
      root.insert(&permissions, None);

      let footer = node(
         Hook::Dialog,
         &Component::Row(Stack {
            gap:   Space::Sm,
            align: Align::Center,
            wrap:  false,
         }),
      )?;
      let cancel = node(Hook::Cancel, &cancel(false))?;
      let create = node(Hook::Create, &create(trim(name).is_empty()))?;
      footer.insert(&cancel, None);
      footer.insert(&create, None);
      let dialog = open_dialog(
         &Dialog {
            title:    "Create Category".to_owned(),
            subtitle: None,
            size:     DialogSize::Medium,
         },
         &root,
         Some(&footer),
      )?;
      Ok(Self {
         serial,
         category,
         name: name.to_owned(),
         copy: true,
         saving: false,
         root,
         input,
         toggle,
         cancel,
         create,
         error: None,
         _footer: footer,
         _dialog: dialog,
      })
   }

   pub const fn copies(&self) -> bool {
      self.copy
   }

   pub const fn saving(&self) -> bool {
      self.saving
   }

   fn draw_buttons(&self) {
      let _ = self.cancel.update(&cancel(self.saving));
      let _ = self
         .create
         .update(&create(self.saving || trim(&self.name).is_empty()));
   }

   pub fn rename(&mut self, text: String) {
      if self.saving {
         self.input.set_input(&self.name);
         return;
      }
      self.name = match cut(&text) {
         Some(kept) => {
            self.input.set_input(kept);
            kept.to_owned()
         },
         None => text,
      };
      self.draw_buttons();
   }

   pub fn set_copy(&mut self, on: bool) {
      if !self.saving {
         self.copy = on;
      }
      let _ = self.toggle.update(&switch(self.copy));
   }

   /// What to create, unless it is being created or has no name.
   pub fn start_saving(&mut self) -> Option<(u64, u64, String, bool)> {
      let name = trim(&self.name).to_owned();
      if self.saving || name.is_empty() {
         return None;
      }
      self.saving = true;
      if let Some(error) = self.error.take() {
         self.root.remove(&error);
      }
      self.draw_buttons();
      Some((self.serial, self.category, name, self.copy))
   }

   pub fn fail(&mut self, reason: &str) {
      self.saving = false;
      self.draw_buttons();
      let notice = boxed(Hook::Dialog, &BoxStyle {
         padding: (12, 8),
         margin: (16, 0),
         background: Some("background-feedback-critical".to_owned()),
         radius: 8,
         ..COLUMN
      })
      .and_then(|notice| {
         notice.insert(&label(reason, 14, 400, "text-feedback-critical")?, None);
         Ok(notice)
      });
      if let Ok(notice) = notice {
         self.root.insert(&notice, None);
         self.error = Some(notice);
      }
   }
}
