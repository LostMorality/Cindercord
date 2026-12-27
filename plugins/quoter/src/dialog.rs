use std::cell::RefCell;

use crate::{
   Options,
   exports::sunbird::plugin::ui_handler::Event as UiEvent,
   image::{
      self,
      Drawn,
      Look,
      PREVIEW,
      Pictures,
      Quote,
      WATERMARK_MAX,
      first_units,
   },
   send::{
      File,
      post_file,
   },
   sunbird::plugin::{
      files::{
         save_as,
         show_picture,
         stage,
      },
      log::{
         Level,
         write,
      },
      storage,
      ui::{
         Align,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Dialog,
         DialogSize,
         Image,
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
         current_place,
         open_dialog,
         toast,
      },
   },
};

const ROOT: u32 = 10;
const GRAYSCALE: u32 = 11;
const GIF: u32 = 12;
const SHOW_WATERMARK: u32 = 13;
const WATERMARK: u32 = 14;
const EXPORT: u32 = 15;
const SEND: u32 = 16;

const CHUNK: usize = 1 << 20;

struct Opened {
   serial:         u64,
   quote:          Quote,
   grayscale:      bool,
   gif:            bool,
   show_watermark: bool,
   watermark:      String,
   /// The quote drawn last, and whether it is a GIF.
   drawn:          Option<(Drawn, bool)>,
   /// Set while a quote is drawn, with whether something changed since.
   drawing:        Option<bool>,
   root:           Node,
   preview:        Option<Node>,
   /// The watermark's box, in the place of `line` while it is shown.
   input:          Node,
   typing:         Node,
   line:           Node,
   gray:           Node,
   _footer:        Node,
   _dialog:        Mounted,
}

thread_local! {
   static OPENED: RefCell<Option<Opened>> = const { RefCell::new(None) };
   static SERIAL: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A switch of the dialog stays as it was left.
fn kept(key: &str, default: bool) -> bool {
   match storage::get(key).as_deref() {
      Some("true") => true,
      Some("false") => false,
      _ => default,
   }
}

fn keep(key: &str, on: bool) {
   if let Err(err) = storage::set(key, if on { "true" } else { "false" }) {
      write(Level::Warn, &format!("keeping {key}: {}", err.name()));
   }
}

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

/// `child` with that much room above and below it.
fn spaced(child: &Node, margin: (u32, u32)) -> Result<Node, UiError> {
   let node = Node::create_box(ROOT, &BoxStyle { margin, ..COLUMN })?;
   node.insert(child, None);
   Ok(node)
}

/// The line under a switch.
fn line() -> Result<Node, UiError> {
   Node::create_box(ROOT, &BoxStyle {
      height: Some(1),
      margin: (20, 20),
      background: Some("border-subtle".to_owned()),
      ..COLUMN
   })
}

fn toggle(tag: u32, label: &str, on: bool) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Toggle(Toggle {
         label: label.to_owned(),
         on,
      }),
   )
}

fn button(tag: u32, label: &str) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label:    label.to_owned(),
         icon:     None,
         style:    ButtonStyle::Primary,
         active:   false,
         disabled: false,
      }),
   )
}

impl Opened {
   fn open(quote: Quote) -> Result<Self, UiError> {
      let serial = SERIAL.get() + 1;
      SERIAL.set(serial);
      let grayscale = kept("grayscale", true);
      let gif = kept("saveAsGif", false);
      let show_watermark = kept("showWatermark", false);
      let watermark = Options::load().watermark;

      let root = Node::create_box(ROOT, &COLUMN)?;
      let gray = toggle(GRAYSCALE, "Grayscale", grayscale)?;
      root.insert(&gray, None);
      root.insert(&line()?, None);
      root.insert(&toggle(GIF, "Save as GIF", gif)?, None);
      let note = Node::create_label(ROOT, &Label {
         text:    "Saves/Sends the image as a GIF instead of a PNG".to_owned(),
         size:    14,
         weight:  400,
         color:   Some("text-subtle".to_owned()),
         opacity: 1.0,
         clip:    false,
      })?;
      root.insert(&note, None);
      root.insert(&line()?, None);
      let marked = toggle(SHOW_WATERMARK, "Show Watermark", show_watermark)?;
      root.insert(&marked, None);
      let input = Node::create(
         WATERMARK,
         &Component::Input(Input {
            initial:     watermark.clone(),
            placeholder: format!("Watermark text (max {WATERMARK_MAX} characters)"),
            style:       InputStyle::Plain,
            multiline:   false,
         }),
      )?;
      let typing = spaced(&input, (28, 20))?;
      let line = line()?;
      root.insert(if show_watermark { &typing } else { &line }, None);

      let footer = Node::create(
         ROOT,
         &Component::Row(Stack {
            gap:   Space::Sm,
            align: Align::Center,
            wrap:  false,
         }),
      )?;
      footer.insert(&button(EXPORT, "Export")?, None);
      footer.insert(&button(SEND, "Send")?, None);
      let dialog = open_dialog(
         &Dialog {
            title:    "Catch Them In 4K.".to_owned(),
            subtitle: None,
            size:     DialogSize::Medium,
         },
         &root,
         Some(&footer),
      )?;
      Ok(Self {
         serial,
         quote,
         grayscale,
         gif,
         show_watermark,
         watermark,
         drawn: None,
         drawing: None,
         root,
         preview: None,
         input,
         typing,
         line,
         gray,
         _footer: footer,
         _dialog: dialog,
      })
   }

   fn look(&self) -> Look {
      Look {
         font:      Options::load().quote_font,
         grayscale: self.grayscale,
         gif:       self.gif,
         watermark: self.show_watermark.then(|| self.watermark.clone()),
      }
   }

   /// Puts the quote drawn last over the switches.
   fn show(&mut self) {
      let Some((drawn, _)) = &self.drawn else {
         return;
      };
      let url = match show_picture(&drawn.shown) {
         Ok(url) => url,
         Err(why) => {
            write(Level::Warn, &format!("no preview: {why}"));
            return;
         },
      };
      let component = Component::Image(Image {
         url,
         width: PREVIEW.0,
         height: PREVIEW.1,
      });
      let shown = if let Some(preview) = &self.preview {
         preview.update(&component)
      } else {
         Node::create(ROOT, &component).and_then(|preview| {
            self
               .root
               .insert(&spaced(&preview, (0, 20))?, Some(&self.gray));
            self.preview = Some(preview);
            Ok(())
         })
      };
      if let Err(err) = shown {
         write(Level::Warn, &format!("no preview: {}", err.name()));
      }
   }

   fn file(&self) -> Option<File> {
      let (drawn, gif) = self.drawn.as_ref()?;
      let start = self
         .quote
         .message
         .split(' ')
         .take(6)
         .collect::<Vec<_>>()
         .join(" ");
      let (extension, mime) = if *gif {
         ("gif", "image/gif")
      } else {
         ("png", "image/png")
      };
      Some(File {
         name: format!(
            "{} - {}.{extension}",
            first_units(&start, 10),
            self.quote.username
         ),
         mime,
         bytes: drawn.file.clone(),
      })
   }
}

/// Draws the quote as the dialog has it, again while that changes meanwhile.
async fn draw() {
   let started = OPENED.with_borrow_mut(|opened| {
      let opened = opened.as_mut()?;
      let busy = opened.drawing.is_some();
      opened.drawing = Some(busy);
      (!busy).then(|| (opened.serial, opened.quote.clone()))
   });
   let Some((serial, quote)) = started else {
      return;
   };
   let mut pictures = Pictures::default();
   loop {
      let look = OPENED.with_borrow_mut(|opened| {
         let opened = opened.as_mut().filter(|opened| opened.serial == serial)?;
         opened.drawing = Some(false);
         Some(opened.look())
      });
      let Some(look) = look else {
         return;
      };
      let made = image::create(&quote, &look, &mut pictures).await;
      let again = OPENED.with_borrow_mut(|opened| {
         let Some(opened) = opened.as_mut().filter(|opened| opened.serial == serial) else {
            return false;
         };
         if opened.drawing == Some(true) {
            return true;
         }
         opened.drawing = None;
         match made {
            Ok(drawn) => {
               opened.drawn = Some((drawn, look.gif));
               opened.show();
            },
            Err(why) => {
               write(Level::Warn, &format!("drawing a quote: {why}"));
               toast("Could not create the quote image");
            },
         }
         false
      });
      if !again {
         return;
      }
   }
}

pub async fn open(quote: Quote) {
   OPENED.set(None);
   match Opened::open(quote) {
      Ok(opened) => OPENED.set(Some(opened)),
      Err(err) => {
         write(Level::Warn, &format!("no dialog: {}", err.name()));
         return;
      },
   }
   draw().await;
}

async fn export(file: File) -> Result<(), String> {
   let Some(saved) = save_as(file.name)
      .await
      .map_err(|err| err.name().to_owned())?
   else {
      return Ok(());
   };
   for chunk in file.bytes.chunks(CHUNK) {
      saved
         .write(chunk.to_vec())
         .await
         .map_err(|err| err.name().to_owned())?;
   }
   Ok(())
}

/// Takes a change in the dialog, and answers whether it changes the quote.
fn change(tag: u32, event: UiEvent) -> bool {
   OPENED.with_borrow_mut(|opened| {
      let Some(opened) = opened.as_mut() else {
         return false;
      };
      match (tag, event) {
         (GRAYSCALE, UiEvent::Toggled(on)) => {
            opened.grayscale = on;
            keep("grayscale", on);
         },
         (GIF, UiEvent::Toggled(on)) => {
            opened.gif = on;
            keep("saveAsGif", on);
         },
         (SHOW_WATERMARK, UiEvent::Toggled(on)) => {
            opened.show_watermark = on;
            keep("showWatermark", on);
            if on {
               opened.root.remove(&opened.line);
               opened.root.insert(&opened.typing, None);
               opened.input.set_input(&opened.watermark);
            } else {
               opened.root.remove(&opened.typing);
               opened.root.insert(&opened.line, None);
            }
         },
         (WATERMARK, UiEvent::Input(typed)) => {
            let short = first_units(&typed, WATERMARK_MAX);
            if short.len() < typed.len() {
               opened.input.set_input(short);
            }
            if opened.watermark == short {
               return false;
            }
            short.clone_into(&mut opened.watermark);
         },
         _ => return false,
      }
      true
   })
}

pub async fn event(tag: u32, event: UiEvent) {
   match (tag, &event) {
      (ROOT, UiEvent::Dismissed) => OPENED.set(None),
      (EXPORT, UiEvent::Press) => {
         let file = OPENED.with_borrow(|opened| opened.as_ref().and_then(Opened::file));
         if let Some(file) = file
            && let Err(why) = export(file).await
         {
            toast(&format!("Could not save the quote ({why})"));
         }
      },
      (SEND, UiEvent::Press) => {
         let file = OPENED.with_borrow(|opened| opened.as_ref().and_then(Opened::file));
         let (Some(file), Some(channel)) = (file, current_place().channel) else {
            return;
         };
         OPENED.set(None);
         // Into the message box, as the original has it, and sent where that
         // can't be reached.
         if stage(channel, file.name.clone(), file.bytes.clone()).await.is_ok() {
            return;
         }
         if let Err(why) = post_file(file, channel).await {
            toast(&format!("Could not send the quote: {why}"));
         }
      },
      _ => {
         if change(tag, event) {
            draw().await;
         }
      },
   }
}
