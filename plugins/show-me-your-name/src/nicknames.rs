//! Nicknames of your own for people, set from the menu on them.

use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
   host::current_user,
   json::Value,
   log::{
      Level,
      write,
   },
   storage,
   surfaces::{
      Listener,
      listen,
   },
   ui::{
      Action,
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Dialog,
      DialogSize,
      Input,
      InputStyle,
      MenuAction,
      MenuSide,
      MenuTarget,
      Mounted,
      Node,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      add_menu_action,
      open_dialog,
      toast,
   },
};
use sunbird_sdk::{
   MenusKind,
   Surface,
};

use crate::{
   Hook,
   UiEvent,
   cached,
   sunbird,
};

const KEY: &str = "customNicknames";
const ROW: &str = "smyn-custom-nickname";
const ADD: &str = "Add SMYN Nickname";
const CHANGE: &str = "Change SMYN Nickname";
const HINT: &str = "Set a custom SMYN nickname for this user. Make use of it by specifying \
                    {custom} in the SMYN template settings.";
/// The most characters a nickname has.
const NAME_MAX: usize = 32;

/// The open dialog.
struct Editor {
   user:    u64,
   text:    String,
   input:   Node,
   _root:   Node,
   _footer: Node,
   _dialog: Mounted,
}

thread_local! {
   static NAMES: RefCell<HashMap<u64, String>> = RefCell::default();
   static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
}

/// Reads the saved nicknames and adds the row on people.
pub fn start() {
   if let Some(saved) = storage::get(KEY).and_then(|saved| Value::parse(&saved)) {
      NAMES.set(
         saved
            .entries()
            .iter()
            .filter_map(|(user, name)| Some((user.parse().ok()?, name.text()?)))
            .collect(),
      );
   }
   let listeners = [
      (Hook::Rows, MenusKind::Rows),
      (Hook::Pressed, MenusKind::Pressed),
   ]
   .into_iter()
   .map(|(hook, kind)| {
      listen(
         hook.into(),
         Surface::Menus.name(),
         kind.name(),
         r#"{"target":"user"}"#,
      )
   })
   .collect::<Result<Vec<_>, _>>();
   match listeners {
      Ok(listeners) => LISTENERS.set(listeners),
      Err(err) => {
         write(
            Level::Info,
            &format!("no menu on people to change: {}", err.name()),
         );
         ACTIONS.set(
            [(Hook::Add, ADD), (Hook::Change, CHANGE)]
               .into_iter()
               .filter_map(|(hook, label)| add_row(hook, label))
               .collect(),
         );
      },
   }
}

fn add_row(hook: Hook, label: &str) -> Option<Action> {
   let action = add_menu_action(hook.into(), MenuTarget::User, &MenuAction {
      row:         Choice {
         label:  label.to_owned(),
         icon:   None,
         danger: false,
      },
      priority:    0,
      conditional: true,
      children:    Vec::new(),
   })
   .inspect_err(|err| write(Level::Info, &format!("no {label} row: {}", err.name())))
   .ok()?;
   let _ = action.place(MenuSide::With, "message-user");
   Some(action)
}

/// The nickname `user` has.
pub fn of(user: u64) -> Option<String> {
   NAMES.with_borrow(|names| names.get(&user).cloned())
}

fn has(user: u64) -> bool {
   NAMES.with_borrow(|names| names.contains_key(&user))
}

/// Whether `user` is someone else, as you give yourself no nickname.
fn other(user: u64) -> bool {
   current_user().is_some_and(|me| me != user)
}

/// Whether the plain row `hook` shows on `user`.
pub fn shows(hook: Hook, user: u64) -> bool {
   other(user)
      && match hook {
         Hook::Add => !has(user),
         Hook::Change => has(user),
         _ => false,
      }
}

/// The person the menu in `payload` is on.
fn person(payload: &Value) -> Option<u64> {
   payload.get("context")?.get("user_id")?.unsigned()
}

pub fn rows(payload: &str) -> Option<String> {
   let user = person(&Value::parse(payload)?)?;
   if !other(user) {
      return None;
   }
   let label = if has(user) { CHANGE } else { ADD };
   Some(format!(
      r#"[{{"id":"{ROW}","label":"{label}","group":["user-profile","message-user"]}}]"#
   ))
}

/// The person whose nickname row was pressed.
pub fn pressed(payload: &str) -> Option<u64> {
   let payload = Value::parse(payload)?;
   if payload.get("id")?.text()? != ROW {
      return None;
   }
   person(&payload)
}

pub async fn open(user: u64) {
   let placeholder = cached(user)
      .await
      .map(|(username, global_name)| global_name.unwrap_or(username))
      .unwrap_or_default();
   // The old dialog goes before the new one, whose events have its tags.
   drop(EDITOR.take());
   match Editor::open(user, placeholder) {
      Ok(editor) => EDITOR.set(Some(editor)),
      Err(err) => {
         write(Level::Warn, &format!("no nickname dialog: {}", err.name()));
         toast("Couldn't open the nickname dialog");
      },
   }
}

/// Handles what happens in the dialog, and tells whose nickname changed.
pub fn dialog_event(hook: Hook, event: UiEvent) -> Option<u64> {
   match (hook, event) {
      (Hook::Dialog, UiEvent::Dismissed) | (Hook::Cancel, UiEvent::Press) => {
         drop(EDITOR.take());
         None
      },
      (Hook::Nickname, UiEvent::Input(text)) => {
         EDITOR.with_borrow_mut(|editor| {
            if let Some(editor) = editor {
               editor.text = text;
            }
         });
         None
      },
      (Hook::Save, UiEvent::Press) => {
         let editor = EDITOR.take()?;
         keep(editor.user, &editor.text);
         Some(editor.user)
      },
      (Hook::Nickname, UiEvent::Submit(text)) => {
         let editor = EDITOR.take()?;
         keep(editor.user, &text);
         Some(editor.user)
      },
      (Hook::Reset, UiEvent::Press) => {
         let user = EDITOR.with_borrow_mut(|editor| {
            let editor = editor.as_mut()?;
            editor.text.clear();
            editor.input.set_input("");
            Some(editor.user)
         })?;
         keep(user, "");
         Some(user)
      },
      _ => None,
   }
}

/// Saves `text` as the nickname of `user`, or takes it off when blank.
fn keep(user: u64, text: &str) {
   let name = text.trim().chars().take(NAME_MAX).collect::<String>();
   let name = name.trim();
   let json = NAMES.with_borrow_mut(|names| {
      if name.is_empty() {
         names.remove(&user);
      } else {
         names.insert(user, name.to_owned());
      }
      let entries = names
         .iter()
         .map(|(user, name)| format!("\"{user}\":{}", quote(name)))
         .collect::<Vec<_>>()
         .join(",");
      format!("{{{entries}}}")
   });
   if storage::set(KEY, &json).is_err() {
      toast("Couldn't save the nickname");
   }
}

fn quote(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for letter in text.chars() {
      match letter {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         control if control < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(control))),
         other => out.push(other),
      }
   }
   out.push('"');
   out
}

fn node(hook: Hook, component: &Component) -> Result<Node, UiError> {
   Node::create(hook.into(), component)
}

fn text(value: &str, style: TextStyle) -> Result<Node, UiError> {
   node(
      Hook::Dialog,
      &Component::Text(Text {
         value: value.to_owned(),
         style,
         color: None,
      }),
   )
}

fn button(hook: Hook, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   node(
      hook,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled: false,
      }),
   )
}

impl Editor {
   fn open(user: u64, placeholder: String) -> Result<Self, UiError> {
      let current = of(user);
      let title = if current.is_some() { CHANGE } else { ADD };
      let initial = current.unwrap_or_default();
      let root = node(
         Hook::Dialog,
         &Component::Column(Stack {
            gap:   Space::Sm,
            align: Align::Stretch,
            wrap:  false,
         }),
      )?;
      root.insert(&text(HINT, TextStyle::Muted)?, None);
      root.insert(&text("SMYN Nickname", TextStyle::Label)?, None);
      let input = node(
         Hook::Nickname,
         &Component::Input(Input {
            initial: initial.clone(),
            placeholder,
            style: InputStyle::Plain,
            multiline: false,
         }),
      )?;
      root.insert(&input, None);
      let line = node(
         Hook::Dialog,
         &Component::Row(Stack {
            gap:   Space::Sm,
            align: Align::Center,
            wrap:  false,
         }),
      )?;
      line.insert(
         &button(Hook::Reset, "Reset SMYN Nickname", ButtonStyle::Ghost)?,
         None,
      );
      root.insert(&line, None);

      let footer = node(
         Hook::Dialog,
         &Component::Row(Stack {
            gap:   Space::Sm,
            align: Align::Center,
            wrap:  false,
         }),
      )?;
      footer.insert(
         &button(Hook::Cancel, "Cancel", ButtonStyle::Secondary)?,
         None,
      );
      footer.insert(&button(Hook::Save, "Save", ButtonStyle::Primary)?, None);
      let dialog = open_dialog(
         &Dialog {
            title:    title.to_owned(),
            subtitle: None,
            size:     DialogSize::Small,
         },
         &root,
         Some(&footer),
      )?;
      Ok(Self {
         user,
         text: initial,
         input,
         _root: root,
         _footer: footer,
         _dialog: dialog,
      })
   }
}
