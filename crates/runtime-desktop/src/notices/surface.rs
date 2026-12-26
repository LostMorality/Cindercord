//! The `notices` surface: toasts in Discord's kinds, notifications that can be
//! clicked, and the bar at the top of the window ([`super::bar`]).

use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
};
use serde::Deserialize;
use serde_json::json;

use super::{
   Notice,
   Picture,
   bar,
};
use crate::{
   surfaces::{
      self,
      unhooked,
   },
   toasts,
};

const PRESSED: &str = "pressed";
const CLOSED: &str = "closed";
/// The longest text of a toast or bar, in characters.
const MAX_TEXT: usize = 500;

#[derive(Deserialize)]
struct ToastArgs {
   text: String,
   #[serde(default)]
   kind: toasts::Kind,
   /// Milliseconds.
   #[serde(default)]
   duration: Option<u64>,
}

#[derive(Deserialize)]
struct NotifyArgs {
   title:   String,
   #[serde(default)]
   body:    Option<String>,
   #[serde(default)]
   sticky:  bool,
   #[serde(default)]
   picture: Option<String>,
   #[serde(default)]
   round:   bool,
}

#[derive(Deserialize)]
struct BarArgs {
   text:   String,
   #[serde(default)]
   button: Option<String>,
   #[serde(default)]
   action: bool,
   #[serde(default)]
   kind:   bar::Kind,
}

#[derive(Deserialize)]
struct CloseArgs {
   id: u64,
}

fn parse<'a, T: Deserialize<'a>>(args: &'a str) -> Result<T, SurfaceError> {
   serde_json::from_str(args).map_err(|err| {
      log::warn!("notices: bad arguments: {err}");
      SurfaceError::Invalid
   })
}

/// `text` in one line with nothing at its ends, refused when nothing is left.
fn line(text: &str) -> Result<String, SurfaceError> {
   let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
   if words.is_empty() {
      return Err(SurfaceError::Invalid);
   }
   Ok(words.chars().take(MAX_TEXT).collect())
}

/// Runs `call`, answering JSON.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   match call.op {
      "toast" => {
         let args: ToastArgs = parse(call.args)?;
         let text = line(&args.text)?;
         let brief = args
            .duration
            .is_some_and(|ms| super::brief::show(call.plugin, &text, args.kind, ms));
         if !brief && !toasts::show(&text, args.kind) {
            stand_in(call.plugin, &text, args.kind);
         }
         Ok("null".to_owned())
      },
      "notify" => {
         let args: NotifyArgs = parse(call.args)?;
         let notice = Notice {
            duration: (!args.sticky).then_some(super::DURATION),
            picture: args.picture.map(|url| {
               Picture {
                  url,
                  round: args.round,
               }
            }),
            ..Notice::plain(call.plugin, &line(&args.title)?, args.body.as_deref())
         };
         let id = super::show(notice).ok_or(SurfaceError::NotFoundInThisBuild)?;
         let plugin = call.plugin.to_owned();
         super::on_press(id, move || send(&plugin, PRESSED, id));
         Ok(json!({ "id": id }).to_string())
      },
      "show-bar" => {
         let args: BarArgs = parse(call.args)?;
         let button = match args.button.as_deref() {
            Some(label) => line(label)?,
            None => "Dismiss".to_owned(),
         };
         let id = bar::show(bar::Bar {
            plugin: call.plugin.to_owned(),
            text: line(&args.text)?,
            button,
            action: args.action,
            kind: args.kind,
         })
         .ok_or(SurfaceError::NotFoundInThisBuild)?;
         Ok(json!({ "id": id }).to_string())
      },
      "close" => {
         let args: CloseArgs = parse(call.args)?;
         if !bar::close(call.plugin, args.id) {
            super::dismiss_of(call.plugin, args.id);
         }
         Ok("null".to_owned())
      },
      other => Err(unhooked(Surface::Notices, other)),
   }
}

/// A banner in the toast's color where Discord's own can't be shown.
fn stand_in(plugin: &str, text: &str, kind: toasts::Kind) {
   let accent = kind
      .token()
      .and_then(crate::mana_theme::read_token)
      .map(crate::mana_theme::color_to_argb);
   let shown = super::show(Notice {
      accent,
      ..Notice::plain(plugin, text, None)
   });
   if shown.is_none() {
      phoenix_ui_desktop::toast(text);
   }
}

/// Sends `kind` with `id` to what `plugin` listens with.
fn send(plugin: &str, kind: &str, id: u64) {
   surfaces::tell(Surface::Notices, kind, plugin, json!({ "id": id }).to_string());
}

pub(super) fn bar_pressed(plugin: &str, id: u64) {
   send(plugin, PRESSED, id);
}

pub(super) fn bar_closed(plugin: &str, id: u64) {
   send(plugin, CLOSED, id);
}

/// Starts `listener`'s events, refusing kinds this build does not have.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   match listener.kind.as_str() {
      PRESSED | CLOSED if super::ready() => Ok(()),
      PRESSED | CLOSED => Err(SurfaceError::NotFoundInThisBuild),
      other => Err(unhooked(Surface::Notices, other)),
   }
}

/// A plugin whose last listener goes stopped or starts anew, and nothing would
/// answer the bars it still shows. Those of one that never listened go with
/// [`super::plugins_changed`].
pub fn unlistened(listener: &SurfaceListener) {
   let listens = [PRESSED, CLOSED].into_iter().any(|kind| {
      surfaces::of(Surface::Notices, kind)
         .iter()
         .any(|held| held.plugin == listener.plugin)
   });
   if !listens {
      bar::retain(|plugin| plugin == listener.plugin);
   }
}

#[cfg(test)]
mod tests {
   use super::{
      BarArgs,
      MAX_TEXT,
      bar,
      line,
   };

   #[test]
   fn texts_fit_one_line() {
      assert_eq!(line("  a\n b ").as_deref(), Ok("a b"));
      assert!(line(" \n").is_err());
      assert_eq!(line(&"x".repeat(900)).map(|text| text.len()), Ok(MAX_TEXT));
   }

   #[test]
   fn a_bar_needs_only_its_text() {
      let args: BarArgs = serde_json::from_str(r#"{"text":"hi"}"#).expect("only a text");
      assert_eq!((args.button, args.action, args.kind), (None, false, bar::Kind::Default));
   }
}
