//! The dialog that sets someone's time zone.

use std::cell::RefCell;

use crate::{
   Hook,
   sunbird::plugin::{
      host::now,
      log::{
         Level,
         write,
      },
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
         Select,
         SelectEntry,
         Space,
         Stack,
         UiError,
         open_dialog,
      },
   },
   zones,
};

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

struct Editor {
   picked:  Picked,
   select:  Node,
   save:    Node,
   _root:   Node,
   _footer: Node,
   _dialog: Mounted,
}

#[derive(Clone)]
pub struct Picked {
   pub user:     u64,
   /// Set for everyone, on the database.
   pub database: bool,
   pub zone:     Option<String>,
}

thread_local! {
   static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
}

/// The zones whose name or offset holds `query`.
fn select(query: &str, selected: Option<&String>) -> Select {
   let query = query.trim().to_lowercase();
   let now = now();
   Select {
      entries:  zones::listed()
         .into_iter()
         .map(|(name, zone)| {
            SelectEntry {
               value: name.to_owned(),
               label: format!("{name} ({})", zone.at(now).1),
            }
         })
         .filter(|entry| {
            let label = entry.label.to_lowercase();
            label.contains(&query) || label.replace('_', " ").contains(&query)
         })
         .collect(),
      selected: selected.cloned(),
   }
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

fn save(disabled: bool) -> Component {
   button("Save", ButtonStyle::Primary, disabled)
}

fn build(picked: Picked) -> Result<Editor, UiError> {
   let root = Node::create_box(Hook::Dialog.into(), &COLUMN)?;
   root.insert(
      &Node::create_label(Hook::Dialog.into(), &Label {
         text:    "Select Timezone".to_owned(),
         size:    16,
         weight:  600,
         color:   Some("text-strong".to_owned()),
         opacity: 1.0,
         clip:    false,
      })?,
      None,
   );
   root.insert(
      &Node::create(
         Hook::Search.into(),
         &Component::Input(Input {
            initial:     String::new(),
            placeholder: "Select a Timezone".to_owned(),
            style:       InputStyle::Search,
            multiline:   false,
         }),
      )?,
      None,
   );
   let select = Node::create_select(Hook::Zone.into(), &select("", picked.zone.as_ref()))?;
   root.insert(&select, None);
   let footer = Node::create(
      Hook::Dialog.into(),
      &Component::Row(Stack {
         gap:   Space::Sm,
         align: Align::Center,
         wrap:  false,
      }),
   )?;
   if !picked.database {
      footer.insert(
         &Node::create(
            Hook::Delete.into(),
            &button("Delete Timezone", ButtonStyle::Danger, false),
         )?,
         None,
      );
   }
   let save = Node::create(Hook::Save.into(), &save(picked.zone.is_none()))?;
   footer.insert(&save, None);
   let dialog = open_dialog(
      &Dialog {
         title:    "Timezones".to_owned(),
         subtitle: None,
         size:     DialogSize::Small,
      },
      &root,
      Some(&footer),
   )?;
   Ok(Editor {
      picked,
      select,
      save,
      _root: root,
      _footer: footer,
      _dialog: dialog,
   })
}

/// Opens the dialog on the zone in `picked`.
pub fn open(picked: Picked) {
   close();
   match build(picked) {
      Ok(editor) => EDITOR.set(Some(editor)),
      Err(err) => write(Level::Error, &format!("opening the dialog: {}", err.name())),
   }
}

/// Closes the dialog, and gives what it held.
pub fn close() -> Option<Picked> {
   EDITOR.take().map(|editor| editor.picked)
}

pub fn search(query: &str) {
   EDITOR.with_borrow(|editor| {
      if let Some(editor) = editor {
         let _ = editor
            .select
            .update_select(&select(query, editor.picked.zone.as_ref()));
      }
   });
}

pub fn pick(zone: String) {
   EDITOR.with_borrow_mut(|editor| {
      if let Some(editor) = editor {
         editor.picked.zone = Some(zone);
         let _ = editor.save.update(&save(false));
      }
   });
}
