//! The lyrics over or under a player, and the dialog with all of them.

use crate::{
   lyrics::{
      self,
      Line,
   },
   options,
   player::Song,
   sunbird::plugin::ui::{
      Align,
      BoxStyle,
      Component,
      Dialog,
      DialogSize,
      Justify,
      Label,
      Motion,
      MotionKind,
      Mounted,
      Node,
      Scroll,
      Select,
      SelectEntry,
      UiError,
      mount,
      open_dialog,
   },
   view::{
      COLUMN,
      ROW,
      View,
      boxed,
      icon,
      image,
      item,
      label,
      look,
      tag,
      with_menu,
   },
};

/// The most room the lines take, and what the note takes with its padding.
const LINES: u32 = 60;
const NOTE: u32 = 36;
/// The side of the dialog that its title's place leaves to its content.
const DIALOG_SIDE: u32 = 24;
/// Taller than any window, which has the dialog scroll by itself.
const TALL: u32 = 10_000;

/// The note of the original, `width` by `height` pixels, which sways.
fn note(width: u32, height: u32, sways: bool) -> Result<Node, UiError> {
   let art = icon(format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 -960 480 720"><path d="m160,-240 q -66,0 -113,-47 -47,-47 -47,-113 0,-66 47,-113 47,-47 113,-47 23,0 42.5,5.5 19.5,5.5 37.5,16.5 v -422 h 240 v 160 H 320 v 400 q 0,66 -47,113 -47,47 -113,47 z"/></svg>"#
   ))?;
   let color = if sways { "text-muted" } else { "text-default" };
   let _ = art.set_icon_color(Some(color));
   let around = boxed(
      0,
      &BoxStyle {
         fill: false,
         width: Some(width),
         height: Some(height),
         ..ROW
      },
      &[&art],
   )?;
   if sways {
      let _ = around.set_motion(Some(&Motion {
         kind:     MotionKind::ShiftX,
         frames:   vec![(0.0, 0.0), (0.5, -10.0), (1.0, 0.0)],
         ms:       2000,
         delay_ms: 0,
         around:   (0.5, 0.5),
      }));
   }
   Ok(around)
}

/// The lyrics as they are to be drawn.
pub struct Sung<'a> {
   pub lines:   Option<&'a [Line]>,
   pub current: Option<usize>,
   pub next:    Option<usize>,
   /// Which version the lines are and those that are saved, for the menu of
   /// Spotify's.
   pub using:   &'static str,
   pub saved:   &'a [&'static str],
}

impl Sung<'_> {
   /// The line sung now, if it has words.
   pub fn text(&self) -> Option<&str> {
      self.lines?.get(self.current?)?.text.as_deref()
   }
}

/// What a strip shows, to draw it only when that changes.
#[derive(PartialEq)]
enum Shown {
   Note,
   /// The three lines around the one that is sung, and which of them that is.
   Lines([Option<Line>; 3], Option<usize>),
}

#[derive(PartialEq)]
struct Drawn {
   shown: Shown,
   using: &'static str,
   saved: Vec<&'static str>,
   /// Whether a line is sung now, which the menu copies.
   sings: bool,
}

impl Drawn {
   /// Whether the versions in the menu are those of `old`.
   fn offers_as(&self, old: &Self) -> bool {
      (self.using, &self.saved, self.shown == Shown::Note)
         == (old.using, &old.saved, old.shown == Shown::Note)
   }
}

pub struct Strip {
   tidal:    bool,
   root:     Node,
   _mounted: Mounted,
   held:     Option<Held>,
   drawn:    Option<Drawn>,
}

/// What is in a strip. Its menu stays the same node as the lines go on, which
/// keeps it open.
struct Held {
   menu:     Node,
   inside:   Node,
   copy:     Node,
   provider: Option<Node>,
}

/// Puts `new` where `old` is in `around`.
fn swap(around: &Node, old: &mut Node, new: Node) {
   around.insert(&new, Some(old));
   around.remove(old);
   *old = new;
}

fn around(height: u32, shown: bool) -> BoxStyle {
   BoxStyle {
      height: Some(height),
      opacity: if shown { 1.0 } else { 0.0 },
      ..COLUMN
   }
}

impl Strip {
   pub fn new(tidal: bool) -> Result<Self, UiError> {
      let root = boxed(0, &around(LINES, false), &[])?;
      Ok(Self {
         tidal,
         _mounted: mount("user-panel", &root)?,
         root,
         held: None,
         drawn: None,
      })
   }

   pub fn show(&mut self, sung: Option<&Sung<'_>>) -> Result<(), UiError> {
      let shown = sung.and_then(|sung| {
         let Some(lines) = sung.lines else {
            return options::on(options::NOTE).then_some(Shown::Note);
         };
         // Between two lines it stays at the last one.
         let at = sung
            .current
            .or_else(|| sung.next?.checked_sub(1))
            .unwrap_or(if lines.len() > 1 { 1 } else { 0 });
         let line = |at: Option<usize>| lines.get(at?).cloned();
         Some(Shown::Lines(
            [
               line(at.checked_sub(1)),
               line(Some(at)),
               line(Some(at + 1)),
            ],
            sung.current.map(|current| current + 1 - at),
         ))
      });
      let (Some(sung), Some(shown)) = (sung, shown) else {
         if self.drawn.take().is_some() {
            self.root.update_box(&around(LINES, false))?;
         }
         return Ok(());
      };
      let now = Drawn {
         shown,
         using: sung.using,
         saved: sung.saved.to_vec(),
         sings: sung.text().is_some(),
      };
      if self.drawn.as_ref() == Some(&now) {
         return Ok(());
      }
      self.lay(&now)?;
      let height = if now.shown == Shown::Note { NOTE } else { LINES };
      self.root.update_box(&around(height, true))?;
      self.drawn = Some(now);
      Ok(())
   }

   fn lay(&mut self, now: &Drawn) -> Result<(), UiError> {
      let inside = self.draw(now)?;
      let copy = || {
         item(
            tag(self.tidal, View::CopyLyric),
            "Copy current lyric",
            !now.sings,
         )
      };
      if let Some(held) = &mut self.held {
         let old = self.drawn.as_ref();
         swap(&held.menu, &mut held.inside, inside);
         if old.is_none_or(|old| old.sings != now.sings) {
            swap(&held.menu, &mut held.copy, copy()?);
         }
         if let Some(versions) = &mut held.provider
            && !old.is_some_and(|old| now.offers_as(old))
         {
            swap(&held.menu, versions, provider(now)?);
         }
         return Ok(());
      }
      let copy = copy()?;
      let menu = with_menu(&inside, &[])?;
      menu.insert(&copy, None);
      let provider = (!self.tidal).then(|| provider(now)).transpose()?;
      if let Some(provider) = &provider {
         menu.insert(provider, None);
      }
      self.root.insert(&menu, None);
      self.held = Some(Held {
         menu,
         inside,
         copy,
         provider,
      });
      Ok(())
   }

   fn draw(&self, now: &Drawn) -> Result<Node, UiError> {
      let inside = boxed(
         tag(self.tidal, View::Strip),
         &BoxStyle {
            justify: Justify::Center,
            align: Align::Center,
            padding: (8, 6),
            height: Some(if now.shown == Shown::Note { NOTE } else { LINES }),
            // Without lyrics TIDAL's opens nothing.
            pressable: !self.tidal || now.shown != Shown::Note,
            ..COLUMN
         },
         &[],
      )?;
      match &now.shown {
         Shown::Note => {
            let note = boxed(
               0,
               &BoxStyle {
                  fill: false,
                  padding: (3, 3),
                  ..ROW
               },
               &[&note(12, 18, true)?],
            )?;
            let _ = note.set_tooltip(Some(if self.tidal {
               "No lyrics found"
            } else {
               "No synced lyrics found"
            }));
            inside.insert(&note, None);
         },
         Shown::Lines(lines, current) => {
            for (at, line) in lines.iter().enumerate() {
               let Some(line) = line else {
                  continue;
               };
               let sung = *current == Some(at);
               let (size, color) = if sung {
                  (14, "text-default")
               } else {
                  (12, "text-muted")
               };
               let words = match &line.text {
                  Some(text) => label(text, size, 400, color, false)?,
                  None => note(12, 18, true)?,
               };
               let place = boxed(
                  0,
                  &BoxStyle {
                     justify: Justify::Center,
                     // TIDAL's fade with how far they are from the one sung.
                     opacity: match (self.tidal, *current) {
                        (true, Some(current)) if at > current => 0.85,
                        (true, Some(current)) if at < current => 0.65,
                        _ => 1.0,
                     },
                     ..ROW
                  },
                  &[&words],
               )?;
               inside.insert(&place, None);
            }
         },
      }
      Ok(inside)
   }
}

/// The row with the versions of the lyrics. Those that are made from lyrics are
/// greyed out without any.
fn provider(now: &Drawn) -> Result<Node, UiError> {
   let menu = Node::create_context_menu(0)?;
   menu.insert(&item(0, "Lyrics Provider", false)?, None);
   let any = !now.saved.is_empty() || matches!(now.shown, Shown::Lines(..));
   let named = |version: &str| {
      if now.saved.contains(&version) {
         format!("{version} (saved)")
      } else {
         version.to_owned()
      }
   };
   let (made, rest) = lyrics::VERSIONS.split_at(if any { lyrics::VERSIONS.len() } else { 1 });
   menu.insert(
      &Node::create_radio(tag(false, View::Provider), &Select {
         entries:  made
            .iter()
            .map(|version| {
               SelectEntry {
                  value: (*version).to_owned(),
                  label: named(version),
               }
            })
            .collect(),
         selected: (now.shown != Shown::Note).then(|| now.using.to_owned()),
      })?,
      None,
   );
   for version in rest {
      menu.insert(&item(0, &named(version), true)?, None);
   }
   Ok(menu)
}

/// `seconds` as the dialog writes it, like `3:07`.
fn stamp(seconds: f64) -> String {
   let seconds = seconds.max(0.0) as u64;
   format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The dialog with every line.
pub struct Lyrics {
   pub tidal: bool,
   song:      Option<Song>,
   lines:     Option<Vec<Line>>,
   words:     Vec<Option<Node>>,
   current:   Option<usize>,
   root:      Node,
   head:      Node,
   body:      Node,
   _dialog:   Mounted,
}

fn line_look(text: &str, sung: bool) -> Label {
   let (size, weight) = if sung { (16, 600) } else { (14, 400) };
   look(text, size, weight, "text-default", false)
}

impl Lyrics {
   pub fn open(tidal: bool, song: Option<Song>, sung: &Sung<'_>) -> Result<Self, UiError> {
      let head = title(tidal, song.as_ref())?;
      let lines = sung.lines.map(<[Line]>::to_vec);
      let (body, words) = body(tidal, lines.as_deref(), sung.current)?;
      let root = boxed(
         tag(tidal, View::Dialog),
         &BoxStyle { gap: 16, ..COLUMN },
         &[&head, &body],
      )?;
      let dialog = open_dialog(
         &Dialog {
            title:    String::new(),
            subtitle: None,
            size:     DialogSize::Medium,
         },
         &root,
         None,
      )?;
      Ok(Self {
         tidal,
         song,
         lines,
         words,
         current: sung.current,
         root,
         head,
         body,
         _dialog: dialog,
      })
   }

   /// Follows the song and its lyrics.
   pub fn follow(&mut self, song: Option<Song>, sung: &Sung<'_>) -> Result<(), UiError> {
      if self.song != song {
         let head = title(self.tidal, song.as_ref())?;
         self.root.insert(&head, Some(&self.head));
         self.root.remove(&self.head);
         self.head = head;
         self.song = song;
      }
      if self.lines.as_deref() != sung.lines {
         self.lines = sung.lines.map(<[Line]>::to_vec);
         let (body, words) = body(self.tidal, self.lines.as_deref(), sung.current)?;
         self.root.insert(&body, Some(&self.body));
         self.root.remove(&self.body);
         (self.body, self.words, self.current) = (body, words, sung.current);
      }
      if self.current != sung.current {
         for (at, sings) in [(self.current, false), (sung.current, true)] {
            let words = at.and_then(|at| {
               let text = self.lines.as_ref()?.get(at)?.text.as_deref()?;
               Some((self.words.get(at)?.as_ref()?, text))
            });
            if let Some((words, text)) = words {
               words.update_label(&line_look(text, sings))?;
            }
         }
         self.current = sung.current;
      }
      Ok(())
   }

   /// When line `at` begins, in seconds.
   pub fn time(&self, at: usize) -> Option<f64> {
      Some(self.lines.as_ref()?.get(at)?.time)
   }
}

/// What is in the place of the dialog's title.
fn title(tidal: bool, song: Option<&Song>) -> Result<Node, UiError> {
   let head = boxed(
      0,
      &BoxStyle {
         gap: 24,
         padding: (DIALOG_SIDE, 0),
         ..ROW
      },
      &[],
   )?;
   let Some(song) = song else {
      if !tidal {
         head.insert(
            &label("No track playing", 14, 600, "text-default", false)?,
            None,
         );
      }
      return Ok(head);
   };
   if let Some(url) = &song.cover {
      // Only Spotify's opens the picture.
      let press = boxed(
         tag(tidal, View::Picture),
         &BoxStyle {
            fill: false,
            width: Some(100),
            height: Some(100),
            pressable: !tidal,
            ..COLUMN
         },
         &[&image(url, 100, 5)?],
      )?;
      head.insert(&press, None);
   }
   let words = boxed(0, &COLUMN, &[&label(
      &song.title.name,
      14,
      600,
      "text-default",
      false,
   )?])?;
   let artists = song
      .artists
      .iter()
      .map(|artist| artist.name.as_str())
      .collect::<Vec<_>>()
      .join(", ");
   words.insert(
      &label(&format!("by {artists}"), 14, 400, "text-default", false)?,
      None,
   );
   if let Some(album) = &song.album {
      words.insert(
         &label(&format!("on {}", album.name), 14, 400, "text-default", false)?,
         None,
      );
   }
   head.insert(&words, None);
   Ok(head)
}

/// The lines, with the words of each to draw it anew once it is sung.
fn body(
   tidal: bool,
   lines: Option<&[Line]>,
   current: Option<usize>,
) -> Result<(Node, Vec<Option<Node>>), UiError> {
   let list = boxed(0, &COLUMN, &[])?;
   let mut all = Vec::new();
   for (at, line) in lines.unwrap_or_default().iter().enumerate() {
      let time = label(&stamp(line.time), 14, 400, "text-muted", false)?;
      let _ = time.set_hover_underline(true);
      let press = boxed(
         tag(tidal, View::Line(at)),
         &BoxStyle {
            fill: false,
            pressable: true,
            ..ROW
         },
         &[&time],
      )?;
      let words = match &line.text {
         Some(text) => {
            Node::create_label(0, &line_look(text, current == Some(at)))?
         },
         None => note(12, 18, !tidal)?,
      };
      let row = boxed(
         0,
         &BoxStyle {
            gap: 7,
            align: Align::Start,
            padding: (8, 4),
            margin: (0, 4),
            ..ROW
         },
         &[
            &press,
            &boxed(0, &COLUMN, &[&words])?,
         ],
      )?;
      list.insert(&row, None);
      all.push(line.text.is_some().then_some(words));
   }
   if lines.is_none() {
      let none = boxed(
         0,
         &BoxStyle {
            justify: Justify::Center,
            padding: (16, 16),
            ..ROW
         },
         &[&label("No lyrics available :(", 14, 400, "text-default", false)?],
      )?;
      list.insert(&none, None);
   }
   let scroll = Node::create(
      0,
      &Component::Scroll(Scroll {
         max_height: Some(TALL),
         columns:    1,
      }),
   )?;
   scroll.insert(&list, None);
   Ok((scroll, all))
}
