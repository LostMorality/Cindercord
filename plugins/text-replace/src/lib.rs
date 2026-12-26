//! TextReplace: find and replace rules, plain and regex, for what you send and
//! for what others wrote as you see it.
//!
//! A settings page can't hold the original's rule cards, so they open from a
//! button on it.

mod editor;
mod rules;

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::{
   messages_handler::Verdict,
   ui_handler::Event,
};
use rules::Rules;
use sunbird::plugin::{
   host::current_user,
   json::Value,
   log::{
      Level,
      write,
   },
   messages::{
      SendHook,
      hook_send,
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
   stores::find_message,
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::UiError,
};
use sunbird_sdk::{
   MessageBodyKind,
   MessageBodyOp,
   Surface,
};

/// The rules as they were kept before, one `find=>replace` to a line.
const LINES: &str = "rules";
const EDIT: &str = "editRules";

/// Channels for sharing and asking for rules, where replacing would be messy:
/// Vencord's rules channel, Equicord's requests channel and both supports.
const EXEMPT: [u64; 4] = [
   1_102_784_112_584_040_479,
   1_419_347_113_745_059_961,
   1_297_590_739_911_573_585,
   1_026_515_880_080_842_772,
];

thread_local! {
   static RULES: RefCell<Rules> = RefCell::default();
   static SEND: RefCell<Option<SendHook>> = const { RefCell::new(None) };
   /// Hears of the messages drawn, while a rule is for those of others.
   static BODIES: RefCell<Option<Listener>> = const { RefCell::new(None) };
   static NO_BODIES: Cell<bool> = const { Cell::new(false) };
}

/// Draws other people's messages anew by the rules as they are now.
fn redraw_others() {
   let wanted = RULES.with_borrow(Rules::reads_others);
   if !wanted && BODIES.with_borrow(Option::is_none) || NO_BODIES.get() {
      return;
   }
   let area = Surface::MessageBody.name();
   if let Err(err) = call(area, MessageBodyOp::Forget.name(), "{}")
      && !matches!(err, UiError::NotOnThisPlatform)
   {
      write(Level::Warn, &format!("others' messages: {}", err.name()));
   }
   if !wanted {
      BODIES.set(None);
   } else if BODIES.with_borrow(Option::is_none) {
      match listen(0, area, MessageBodyKind::Drawn.name(), "null") {
         Ok(listener) => BODIES.set(Some(listener)),
         Err(err) => {
            NO_BODIES.set(true);
            write(
               Level::Warn,
               &format!("others' messages stay as they are: {}", err.name()),
            );
         },
      }
   }
}

fn old_lines() -> String {
   define(&[Spec {
      key:         LINES.to_owned(),
      title:       "Rules".to_owned(),
      description: None,
      kind:        Kind::Multiline(String::new()),
   }]);
   match settings::get(LINES) {
      settings::Value::Text(lines) => lines,
      _ => String::new(),
   }
}

struct TextReplace;

#[sunbird_sdk::plugin(
   grants: [messages, http, files, gateway, surfaces],
   description: "Replace text in your messages. You can find pre-made rules in the #textreplace-rules channel in Vencord's Server",
   version: "1.0.1",
   min_sunbird: "2026.12.24.0100",
   author: "amaanq",
)]
impl Plugin for TextReplace {
   async fn init() -> Result<(), String> {
      RULES.set(Rules::load(old_lines));
      let embedded = editor::embed(EDIT).is_ok();
      define_page(&[Field {
         key:         EDIT.to_owned(),
         title:       "Edit Rules".to_owned(),
         description: Some(
            "Simple and regex replacements, a rule tester, and import and export".to_owned(),
         ),
         kind:        if embedded {
            FieldKind::Notice(false)
         } else {
            FieldKind::Basic(Kind::Button(None))
         },
      }]);
      SEND.set(Some(hook_send(0)));
      redraw_others();
      Ok(())
   }

   fn send(_tag: u32, text: String, place: Place) -> Verdict {
      if place
         .channel
         .is_some_and(|channel| EXEMPT.contains(&channel))
      {
         return Verdict::Keep;
      }
      let out = RULES.with_borrow(|rules| rules.apply(&text, rules::MINE));
      if out == text {
         Verdict::Keep
      } else {
         Verdict::Replace(out)
      }
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let Some(payload) = Value::parse(&payload) else {
         return;
      };
      let (Some(message), Some(content)) = (
         payload.get("message").and_then(|id| id.unsigned()),
         payload.get("content").and_then(|content| content.text()),
      ) else {
         return;
      };
      let replaced = || RULES.with_borrow(|rules| rules.apply(&content, rules::OTHERS));
      if replaced() == content {
         return;
      }
      let author = find_message(message)
         .await
         .and_then(|message| message.author()?.id());
      if author.is_none() || author == current_user() {
         return;
      }
      // The rules may have changed while the author was looked up.
      let out = replaced();
      if out == content {
         return;
      }
      let args = format!(
         "{{\"message\":\"{message}\",\"blocks\":[{{\"text\":{}}}]}}",
         out.to_json()
      );
      if let Err(err) = call(
         Surface::MessageBody.name(),
         MessageBodyOp::Set.name(),
         &args,
      ) {
         write(Level::Warn, &format!("others' messages: {}", err.name()));
      }
   }

   async fn setting_pressed(key: String) {
      if key == EDIT {
         editor::open();
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      editor::event(tag, event).await;
   }
}
