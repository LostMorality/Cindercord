//! What Discord sees right now, on the settings page.

use super::{
   REFUSED_KEY,
   TAG_INERT,
   TAG_RECONNECT,
   answered,
   client_label,
   current,
   effective,
   flag,
   sent,
   sunbird::plugin::ui::{
      Align,
      BoxStyle,
      Button,
      ButtonStyle,
      Component,
      Justify,
      Label,
      Mounted,
      Node,
      UiError,
      mount,
   },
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

const ROW: BoxStyle = BoxStyle {
   row: true,
   align: Align::Center,
   ..COLUMN
};

const TEXT: &str = "text-default";

pub struct Panel {
   root:     Node,
   body:     Node,
   _mounted: Mounted,
}

fn boxed(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(TAG_INERT, style)
}

fn words(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(TAG_INERT, &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
}

/// `os` with each word's first letter large.
fn capitalized(os: &str) -> String {
   let mut out = String::with_capacity(os.len());
   let mut first = true;
   for letter in os.chars() {
      if first {
         out.extend(letter.to_uppercase());
      } else {
         out.push(letter);
      }
      first = letter.is_whitespace();
   }
   out
}

fn body() -> Result<Node, UiError> {
   let body = boxed(&COLUMN)?;
   body.insert(
      &words("What Discord sees right now", 16, 500, TEXT)?,
      None,
   );
   let (picked, refused, answer) = (current(), flag(REFUSED_KEY), answered());
   let line = boxed(&BoxStyle {
      gap: 0,
      wrap: true,
      ..ROW
   })?;
   line.insert(&words("Picked: ", 14, 400, TEXT)?, None);
   line.insert(&words(picked.label(), 14, 700, TEXT)?, None);
   if refused {
      line.insert(
         &words(
            ". Discord refused it, so you're on your real platform until you pick again",
            14,
            400,
            TEXT,
         )?,
         None,
      );
   }
   let shown = answer
      .as_ref()
      .and_then(|answer| answer.shown.as_deref());
   if let Some(shown) = shown {
      let right = effective() == super::Platform::Off || refused || shown == picked.shows();
      line.insert(&words(". This session shows as ", 14, 400, TEXT)?, None);
      line.insert(
         &words(
            client_label(shown),
            14,
            700,
            if right {
               "status-positive"
            } else {
               "status-danger"
            },
         )?,
         None,
      );
      line.insert(&words(".", 14, 400, TEXT)?, None);
   }
   body.insert(&line, None);
   let sessions = answer.map(|answer| answer.sessions).unwrap_or_default();
   if !sessions.is_empty() {
      let list = boxed(&BoxStyle { gap: 4, ..COLUMN })?;
      for session in &sessions {
         let row = boxed(&ROW)?;
         row.insert(&words(client_label(&session.client), 14, 400, TEXT)?, None);
         row.insert(
            &words(&capitalized(&session.os), 14, 400, "text-muted")?,
            None,
         );
         if session.mine {
            let tag = boxed(&BoxStyle {
               fill: false,
               padding: (6, 0),
               background: Some("brand-500".to_owned()),
               radius: 4,
               ..ROW
            })?;
            tag.insert(&words("this one", 12, 400, "white-500")?, None);
            row.insert(&tag, None);
         }
         list.insert(&row, None);
      }
      body.insert(&list, None);
   }
   if refused || effective() != sent() {
      let line = boxed(&ROW)?;
      line.insert(
         &Node::create(
            TAG_RECONNECT,
            &Component::Button(Button {
               label:    "Reconnect now".to_owned(),
               icon:     None,
               style:    ButtonStyle::Secondary,
               active:   false,
               disabled: false,
            }),
         )?,
         None,
      );
      body.insert(&line, None);
   }
   Ok(body)
}

impl Panel {
   /// Puts the panel in place of the notice `key`.
   pub fn new(key: &str) -> Result<Self, UiError> {
      let root = boxed(&BoxStyle {
         padding: (12, 12),
         background: Some("background-base-lower".to_owned()),
         radius: 8,
         ..COLUMN
      })?;
      let body = body()?;
      root.insert(&body, None);
      Ok(Self {
         _mounted: mount(&format!("settings-page:{key}"), &root)?,
         root,
         body,
      })
   }

   pub fn redraw(&mut self) -> Result<(), UiError> {
      let body = body()?;
      self.root.insert(&body, Some(&self.body));
      self.root.remove(&self.body);
      self.body = body;
      Ok(())
   }
}
