//! The QuickCSS editor. The original opens one in a window of its own.

use std::cell::RefCell;

use sunbird_sdk::{
   PluginStoreOp,
   Surface,
   ToastKind,
};

use crate::{
   CSS,
   CSS_TEXT,
   ToJson,
   drop_keys,
   look::{
      BOX,
      input,
   },
   retake_keys,
   show_toast,
   sunbird::plugin::{
      host::sleep,
      json::Value,
      log::{
         Level,
         write,
      },
      surfaces::call,
      ui::{
         Dialog,
         DialogSize,
         Mounted,
         Node,
         UiError,
         open_wide_dialog,
      },
   },
};

/// How long after the last key what was typed is saved.
const SAVE_MS: u32 = 300;

struct Editor {
   _dialog: Mounted,
   _root:   Node,
   /// Counts the changes, so that only the wait after the last one saves.
   changes: u64,
}

thread_local! {
   static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
   /// What is typed and not saved yet. It outlives the editor when it can't be
   /// saved, for the next one to start from.
   static UNSAVED: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn store(op: PluginStoreOp, args: &str) -> Result<String, UiError> {
   call(Surface::PluginStore.name(), op.name(), args)
}

fn build(css: &str) -> Result<Editor, UiError> {
   let root = Node::create_box(CSS, &BOX)?;
   let text = input(CSS_TEXT, css, "", true)?;
   root.insert(&text, None);
   let dialog = open_wide_dialog(
      &Dialog {
         title:    "QuickCSS Editor".to_owned(),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      None,
   )?;
   let _ = text.focus_input();
   Ok(Editor {
      _dialog: dialog,
      _root:   root,
      changes: 0,
   })
}

pub fn open() {
   close();
   // Without what is there now, saving would lose it.
   let css = UNSAVED.with_borrow(Clone::clone).or_else(|| {
      let answer = store(PluginStoreOp::QuickCss, "{}").ok()?;
      Value::parse(&answer)?.get("css")?.text()
   });
   let Some(css) = css else {
      write(Level::Warn, "QuickCSS can't be read");
      show_toast("Unable to open QuickCSS.", ToastKind::Critical);
      return;
   };
   match build(&css) {
      Ok(editor) => {
         EDITOR.set(Some(editor));
         // They would act on the palette left open under it.
         drop_keys();
      },
      Err(err) => write(Level::Warn, &format!("no QuickCSS editor: {}", err.name())),
   }
}

fn save() {
   let Some(css) = UNSAVED.take() else {
      return;
   };
   let args = format!(r#"{{"css":{}}}"#, css.to_json());
   if let Err(err) = store(PluginStoreOp::SetQuickCss, &args) {
      write(Level::Warn, &format!("QuickCSS: {}", err.name()));
      show_toast("Unable to save QuickCSS.", ToastKind::Critical);
      UNSAVED.set(Some(css));
   }
}

pub async fn typed(css: String) {
   let Some(changes) = EDITOR.with_borrow_mut(|editor| {
      let editor = editor.as_mut()?;
      editor.changes += 1;
      Some(editor.changes)
   }) else {
      return;
   };
   UNSAVED.set(Some(css));
   sleep(SAVE_MS).await;
   let last = EDITOR.with_borrow(|editor| {
      editor
         .as_ref()
         .is_some_and(|editor| editor.changes == changes)
   });
   if last {
      save();
   }
}

pub fn close() {
   if EDITOR.take().is_some() {
      save();
      retake_keys();
   }
}
