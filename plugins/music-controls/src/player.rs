//! A player drawn as the original's: the cover and the names of the song, the
//! bar that seeks, and the buttons.

use std::cell::RefCell;

use crate::{
   Controls,
   buttons,
   duration,
   options,
   sunbird::plugin::{
      surfaces::call,
      types::Icon,
      ui::{
         BoxHover,
         BoxStyle,
         Component,
         Justify,
         Label,
         Layer,
         Mounted,
         Node,
         Slider,
         SliderBar,
         Text,
         TextStyle,
         UiError,
         mount,
      },
   },
   view::{
      Act,
      COLUMN,
      ROW,
      View,
      boxed,
      image,
      item,
      label,
      look,
      tag,
      with_menu,
   },
};

const PADDING: u32 = 12;
/// The cover beside the names, and the row they are in.
const COVER: u32 = 43;
const INFO: u32 = 48;
/// The bar with what is over and under it.
const OVER_BAR: u32 = 8;
const BAR: u32 = 24;
const PROGRESS: u32 = OVER_BAR + BAR + 5 + 14;
/// How far under the bar's top the times are.
const TIMES: i32 = 18;
const BUTTON: u32 = 32;
/// The code font of Discord's client.
const CODE: &str = "gg sans mono";
/// How wide a panel is until the client says.
const WIDE: u32 = 240;

/// A name that may lead somewhere.
#[derive(Clone, PartialEq)]
pub struct Name {
   pub name: String,
   /// `Song`, `Artist` or `Album`.
   pub kind: &'static str,
   pub url:  Option<String>,
}

#[derive(Clone, PartialEq)]
pub struct Song {
   pub cover:   Option<String>,
   pub title:   Name,
   pub artists: Vec<Name>,
   pub album:   Option<Name>,
}

impl Song {
   /// What `View::Link` counts: the song, its artists and its album.
   pub fn names(&self) -> Vec<&Name> {
      std::iter::once(&self.title)
         .chain(&self.artists)
         .chain(&self.album)
         .collect()
   }
}

pub struct Playing {
   pub song:     Song,
   /// Milliseconds.
   pub position: f64,
   pub length:   f64,
   pub controls: Controls,
   /// In percent.
   pub volume:   f64,
}

struct Drawn {
   song:     Song,
   volume:   f64,
   controls: Controls,
   /// Seconds into the song, and its length in milliseconds.
   at:       (u64, u64),
}

pub struct Player {
   tidal:    bool,
   root:     Node,
   _mounted: Mounted,
   /// Holds the cover and the names.
   info:     Node,
   held:     Option<Node>,
   bar:      Node,
   times:    [Node; 2],
   row:      Node,
   buttons:  RefCell<Option<Node>>,
   /// The volume in the menu of the cover.
   volume:   RefCell<Option<Node>>,
   /// How high it is without `info`, which is `height` high.
   base:     u32,
   height:   u32,
   drawn:    Option<Drawn>,
   expanded: bool,
}

/// The box a player is in.
fn around(tidal: bool, height: u32, shown: bool) -> BoxStyle {
   BoxStyle {
      padding: (PADDING, PADDING),
      height: Some(height),
      background: tidal.then(|| "background-base-low".to_owned()),
      opacity: if shown { 1.0 } else { 0.0 },
      ..COLUMN
   }
}

fn time(text: &str) -> Label {
   look(text, 12, 500, "text-default", false)
}

const fn slider(at: f32, length: f32) -> Slider {
   Slider {
      min:   0.0,
      max:   length,
      step:  1.0,
      value: at,
      marks: Vec::new(),
   }
}

const fn loudness(volume: f64) -> Slider {
   slider(volume as f32, 100.0)
}

/// How wide and high the cover is when it takes the place of the names.
fn whole() -> u32 {
   let wide = call(
      sunbird_sdk::Surface::Window.name(),
      sunbird_sdk::WindowOp::UserPanelWidth.name(),
      "{}",
   );
   let wide = wide
      .ok()
      .and_then(|wide| wide.parse::<f32>().ok())
      .map_or(WIDE, |wide| wide as u32);
   wide.saturating_sub(2 * PADDING).max(COVER)
}

impl Player {
   pub fn new(tidal: bool) -> Result<Self, UiError> {
      let bar = Node::create_slider(tag(tidal, View::Seek), &slider(0.0, 1.0))?;
      bar.set_slider_bar(Some(&if tidal {
         SliderBar {
            height:      3,
            fill:        "#ff0033 #ff2791".to_owned(),
            hover_fill:  "#ff0033 #ff2791".to_owned(),
            track:       "background-mod-strong".to_owned(),
            thumb:       12,
            thumb_color: "#ff0033".to_owned(),
         }
      } else {
         SliderBar {
            height:      3,
            fill:        "interactive-icon-active".to_owned(),
            hover_fill:  "#1db954".to_owned(),
            track:       "background-mod-strong".to_owned(),
            thumb:       16,
            thumb_color: "interactive-icon-active".to_owned(),
         }
      }))?;
      let on = |left: bool| {
         let time = Node::create_label(0, &time(""))?;
         // Without that font the times are in Discord's own.
         let _ = time.set_label_font(Some(CODE));
         let around = boxed(
            0,
            &BoxStyle {
               fill: false,
               ..ROW
            },
            &[&time],
         )?;
         around.set_layer(Some(Layer {
            top:    Some(TIMES),
            right:  (!left).then_some(0),
            bottom: None,
            left:   left.then_some(0),
            floats: false,
         }))?;
         Ok::<_, UiError>((time, around))
      };
      let ((start, on_left), (end, on_right)) = (on(true)?, on(false)?);
      // Under the bar, so a press on its ends still reaches it.
      let around_bar = boxed(
         0,
         &BoxStyle {
            height: Some(BAR),
            ..COLUMN
         },
         &[&on_left, &on_right, &bar],
      )?;
      let space = boxed(
         0,
         &BoxStyle {
            height: Some(OVER_BAR),
            ..COLUMN
         },
         &[],
      )?;
      let progress = boxed(
         0,
         &BoxStyle {
            height: Some(PROGRESS),
            ..COLUMN
         },
         &[&space, &around_bar],
      )?;
      let info = boxed(0, &COLUMN, &[])?;
      let row = boxed(
         0,
         &BoxStyle {
            justify: Justify::Center,
            height: Some(BUTTON),
            ..ROW
         },
         &[],
      )?;
      // A host that can't tell what is under the pointer shows them always.
      let hides = options::on(options::HOVER) && row.set_hover_shown(true).is_ok();
      let base = 2 * PADDING + PROGRESS + if hides { 0 } else { BUTTON };
      let root = boxed(0, &around(tidal, base + INFO, false), &[&info, &progress, &row])?;
      Ok(Self {
         tidal,
         _mounted: mount("user-panel", &root)?,
         root,
         info,
         bar,
         times: [start, end],
         row,
         base,
         held: None,
         buttons: RefCell::new(None),
         volume: RefCell::new(None),
         drawn: None,
         height: 0,
         expanded: false,
      })
   }

   /// Shows the cover alone, or with the names again.
   pub fn expand(&mut self) -> Result<(), UiError> {
      self.expanded = !self.expanded;
      if let Some(drawn) = &self.drawn {
         let song = drawn.song.clone();
         let volume = drawn.volume;
         self.lay(&song, volume)?;
      }
      Ok(())
   }

   /// Draws `playing`, or nothing.
   pub fn show(&mut self, playing: Option<Playing>) -> Result<(), UiError> {
      let Some(playing) = playing else {
         if self.drawn.take().is_some() {
            self.root.update_box(&around(self.tidal, self.base + INFO, false))?;
         }
         return Ok(());
      };
      let old = self.drawn.as_ref();
      let hidden = old.is_none();
      if old.is_none_or(|old| old.controls != playing.controls) {
         self.lay_buttons(playing.controls)?;
      }
      let volume = playing.volume.clamp(0.0, 100.0);
      let same = old.is_some_and(|old| old.song == playing.song);
      let louder = old.is_some_and(|old| (old.volume - volume).abs() >= 0.5);
      if !same {
         self.lay(&playing.song, volume)?;
      } else if hidden {
         self.fit()?;
      }
      // By itself, so that the menu it is in stays open.
      if same
         && louder
         && let Some(node) = &*self.volume.borrow()
      {
         node.update_slider(&loudness(volume))?;
      }
      // Whole seconds, so that it is drawn once for each.
      let length = playing.length.max(0.0);
      let at = playing.position.clamp(0.0, length);
      let seconds = (at as u64 / 1000, length as u64);
      if self.drawn.as_ref().is_none_or(|old| old.at != seconds) {
         self
            .bar
            .update_slider(&slider(at as f32, (length as f32).max(1.0)))?;
         for (label, ms) in self.times.iter().zip([at as u64, length as u64]) {
            label.update_label(&time(&duration(ms, self.tidal)))?;
         }
      }
      self.drawn = Some(Drawn {
         song: playing.song,
         volume,
         controls: playing.controls,
         at: seconds,
      });
      Ok(())
   }

   fn lay(&mut self, song: &Song, volume: f64) -> Result<(), UiError> {
      let cover = song.cover.as_deref();
      let expanded = cover.filter(|_| self.expanded);
      let (new, height) = if let Some(url) = expanded {
         let side = whole();
         (self.cover(url, song, side, volume)?, side)
      } else {
         let row = boxed(
            0,
            &BoxStyle {
               gap: 8,
               height: Some(INFO),
               ..ROW
            },
            &[],
         )?;
         if let Some(url) = cover {
            row.insert(&self.cover(url, song, COVER, volume)?, None);
         }
         row.insert(&self.names(song)?, None);
         (row, INFO)
      };
      self.info.insert(&new, None);
      if let Some(old) = self.held.replace(new) {
         self.info.remove(&old);
      }
      self.height = height;
      self.fit()
   }

   /// Has the client leave the room that is needed.
   fn fit(&self) -> Result<(), UiError> {
      self
         .root
         .update_box(&around(self.tidal, self.base + self.height, true))
   }

   fn cover(&self, url: &str, song: &Song, side: u32, volume: f64) -> Result<Node, UiError> {
      let press = boxed(
         tag(self.tidal, View::Cover),
         &BoxStyle {
            fill: false,
            width: Some(side),
            height: Some(side),
            pressable: true,
            ..COLUMN
         },
         &[&image(url, side, 3)?],
      )?;
      let mut rows = Vec::new();
      if !self.tidal {
         let leads = song.album.as_ref().is_some_and(|album| album.url.is_some());
         rows.push(item(tag(false, View::OpenAlbum), "Open Album", !leads)?);
      }
      rows.push(item(tag(self.tidal, View::Picture), "View Album Cover", false)?);
      rows.push(Node::create(
         0,
         &Component::Text(Text {
            value: "Volume".to_owned(),
            style: TextStyle::Body,
            color: None,
         }),
      )?);
      // A client without Discord's slider has the rest of the menu.
      let volume = Node::create_slider(tag(self.tidal, View::Volume), &loudness(volume)).ok();
      if volume.is_none() {
         rows.pop();
      }
      let menu = with_menu(&press, &rows)?;
      if let Some(volume) = &volume {
         menu.insert(volume, None);
      }
      self.volume.replace(volume);
      Ok(menu)
   }

   /// `name` with what a press and a right click on it do.
   fn name(&self, at: usize, name: &Name, look: (u32, u32, &str), wide: bool) -> Result<Node, UiError> {
      let (size, weight, color) = look;
      let words = label(&name.name, size, weight, color, true)?;
      let _ = words.set_tooltip(Some(&name.name));
      let style = BoxStyle {
         fill: wide,
         ..ROW
      };
      if name.url.is_none() {
         return boxed(0, &style, &[&words]);
      }
      let _ = words.set_hover_underline(true);
      let press = boxed(
         tag(self.tidal, View::Link(at, Act::Open)),
         &BoxStyle {
            pressable: true,
            ..style
         },
         &[&words],
      )?;
      let act = |act, label: &str| item(tag(self.tidal, View::Link(at, act)), label, false);
      let kind = name.kind;
      let rows = if self.tidal {
         let name = format!("\"{}\"", name.name);
         vec![
            act(Act::CopyLink, &format!("Copy {name} Link"))?,
            act(Act::Open, &format!("Open {name} in Tidal"))?,
         ]
      } else {
         vec![
            act(Act::CopyName, &format!("Copy {kind} Name"))?,
            act(Act::CopyLink, &format!("Copy {kind} Link"))?,
            act(Act::Open, &format!("Open {kind} in Spotify"))?,
         ]
      };
      with_menu(&press, &rows)
   }

   fn names(&self, song: &Song) -> Result<Node, UiError> {
      let names = boxed(
         0,
         &BoxStyle {
            padding: (3, 3),
            justify: Justify::Center,
            ..COLUMN
         },
         &[],
      )?;
      names.insert(&self.name(0, &song.title, (14, 600, "text-strong"), true)?, None);
      // Only TIDAL's player shows the words before the names, which the style
      // of Spotify's hides, and it draws them larger.
      let size = if self.tidal { 14 } else { 12 };
      let line = |word: &str| {
         let line = boxed(0, &ROW, &[])?;
         if self.tidal {
            line.insert(&label(word, size, 400, "text-default", false)?, None);
         }
         Ok::<_, UiError>(line)
      };
      if song.artists.iter().any(|artist| !artist.name.is_empty()) {
         let line = line("by\u{a0}")?;
         for (at, artist) in song.artists.iter().enumerate() {
            if at > 0 {
               line.insert(&label(",\u{a0}", size, 400, "text-default", false)?, None);
            }
            line.insert(&self.name(1 + at, artist, (size, 400, "text-strong"), false)?, None);
         }
         names.insert(&line, None);
      }
      if let Some(album) = &song.album {
         let line = line("on\u{a0}")?;
         let at = 1 + song.artists.len();
         line.insert(&self.name(at, album, (size, 400, "text-strong"), false)?, None);
         names.insert(&line, None);
      }
      Ok(names)
   }

   fn lay_buttons(&self, controls: Controls) -> Result<(), UiError> {
      let on = if self.tidal {
         ["#ff00331a", "#ff003333"]
      } else {
         ["#1db9541a", "#1db95433"]
      };
      let row = boxed(
         0,
         &BoxStyle {
            fill: false,
            ..ROW
         },
         &[],
      )?;
      for button in buttons(controls) {
         let Some(Icon::Svg(svg)) = button.icon else {
            continue;
         };
         let side = if matches!(button.label.as_str(), "shuffle" | "repeat") {
            22
         } else {
            24
         };
         let art = |color: &str| {
            let sized = format!(r#"<svg width="{side}" height="{side}" "#);
            let art = Node::create(
               0,
               &Component::Icon(Icon::Svg(svg.replacen("<svg ", &sized, 1))),
            )?;
            art.set_icon_color(Some(color))?;
            boxed(
               0,
               &BoxStyle {
                  fill: false,
                  width: Some(side),
                  height: Some(side),
                  ..ROW
               },
               &[&art],
            )
         };
         let press = boxed(
            button.tag,
            &BoxStyle {
               fill: false,
               justify: Justify::Center,
               width: Some(BUTTON),
               height: Some(BUTTON),
               margin: (2, 0),
               radius: 8,
               background: button.active.then(|| on[0].to_owned()),
               hover: Some(BoxHover {
                  background: Some(
                     if button.active { on[1] } else { "background-mod-strong" }.to_owned(),
                  ),
                  border:     None,
                  opacity:    1.0,
               }),
               pressable: true,
               ..ROW
            },
            &[&art("interactive-icon-default")?],
         )?;
         // The brighter icon lies over the other while the pointer is there.
         let edge = i32::try_from((BUTTON - side) / 2).unwrap_or(0);
         let lit = art("interactive-icon-hover")?;
         let laid = lit.set_layer(Some(Layer {
            top:    Some(edge),
            right:  None,
            bottom: None,
            left:   Some(edge),
            floats: false,
         }));
         if laid.is_ok() && lit.set_hover_shown(true).is_ok() {
            press.insert(&lit, None);
         }
         row.insert(&press, None);
      }
      self.row.insert(&row, None);
      if let Some(old) = self.buttons.replace(Some(row)) {
         self.row.remove(&old);
      }
      Ok(())
   }
}
