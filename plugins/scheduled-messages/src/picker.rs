//! The date and time field of the dialog, drawn as a browser's is.

use sunbird_sdk::date_time::{
   DateTimePicker,
   Part,
   Press,
   WEEK,
   parse,
};

use crate::{
   DAY,
   FIELD,
   HOUR,
   MINUTE,
   PICKER,
   dialogs::{
      CALENDAR,
      COLUMN,
      LINE,
      around,
      icon,
      label,
      words_of,
   },
   sunbird::plugin::{
      host::now,
      ui::{
         Align,
         BoxHover,
         BoxStyle,
         Component,
         Input,
         InputStyle,
         Justify,
         Layer,
         Node,
         Scroll,
         UiError,
      },
   },
   time::local_now,
};

/// The tags from [`PICKER`] on, those of the field's parts last.
const OPEN: u32 = 0;
const POPUP: u32 = 1;
const EARLIER: u32 = 2;
const LATER: u32 = 3;
const CLEARED: u32 = 4;
const TODAY: u32 = 5;
const MORNING: u32 = 6;
const AFTERNOON: u32 = 7;
const PARTS: u32 = 10;

const UP: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#000" d="M4 12l1.41 1.41L11 7.83V20h2V7.83l5.58 5.59L20 12l-8-8-8 8z"/></svg>"##;
const DOWN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#000" d="M20 12l-1.41-1.41L13 16.17V4h-2v12.17l-5.58-5.59L4 12l8 8 8-8z"/></svg>"##;

const CELL: u32 = 32;
const HIGH: u32 = 28;
const TIME: u32 = 44;
/// How high the weeks and their heading are, which the columns beside them
/// match.
const WEEKS: u32 = HIGH * 7;

/// The field with its popup, and what is in it.
pub struct Picker {
   pub root: Node,
   held:     DateTimePicker,
   field:    Node,
   parts:    Option<Node>,
   popup:    Option<Popup>,
   /// The box that takes the keys, out of sight. `None` where a page can't hold
   /// one there, which shows it in place of the parts.
   keys:     Node,
   hidden:   bool,
}

struct Popup {
   root:    Node,
   columns: Node,
   month:   Node,
   /// The hours, minutes and halves, which stay so that they keep where they
   /// are scrolled to.
   times:   Vec<Time>,
}

struct Time {
   part:   Part,
   value:  u64,
   picked: bool,
   around: Node,
   words:  Node,
}

fn hover() -> BoxHover {
   BoxHover {
      background: Some("background-mod-strong".to_owned()),
      border:     None,
      opacity:    1.0,
   }
}

/// A box to press that is `width` by [`HIGH`].
fn cell(width: u32, picked: bool) -> BoxStyle {
   BoxStyle {
      fill: false,
      justify: Justify::Center,
      width: Some(width),
      height: Some(HIGH),
      radius: 4,
      background: picked.then(|| "background-brand".to_owned()),
      hover: (!picked).then(hover),
      pressable: true,
      ..LINE
   }
}

const fn color(picked: bool) -> &'static str {
   if picked { "#ffffff" } else { "text-default" }
}

impl Picker {
   pub fn new() -> Result<Self, UiError> {
      let field = Node::create_box(0, &BoxStyle {
         padding: (10, 10),
         radius: 3,
         justify: Justify::Between,
         background: Some("input-background-default".to_owned()),
         ..LINE
      })?;
      let keys = Node::create(
         FIELD,
         &Component::Input(Input {
            initial:     DateTimePicker::EMPTY.to_owned(),
            // Only seen where the box is.
            placeholder: "mm/dd/yyyy, hh:mm AM".to_owned(),
            style:       InputStyle::Plain,
            multiline:   false,
         }),
      )?;
      let away = around(
         0,
         &BoxStyle {
            fill: false,
            width: Some(1),
            height: Some(1),
            opacity: 0.0,
            ..COLUMN
         },
         &[&keys],
      )?;
      let hidden = away
         .set_layer(Some(Layer {
            top:    Some(0),
            right:  None,
            bottom: None,
            left:   Some(0),
            floats: false,
         }))
         .is_ok();
      let root = Node::create_box(0, &COLUMN)?;
      if hidden {
         field.insert(&away, None);
         root.insert(&field, None);
      } else {
         keys.set_input("");
         root.insert(&keys, None);
      }
      let mut picker = Self {
         root,
         held: DateTimePicker::default(),
         field,
         parts: None,
         popup: None,
         keys,
         hidden,
      };
      picker.draw()?;
      Ok(picker)
   }

   /// The local time in it, `None` while it is not whole.
   pub fn local(&self) -> Option<u64> {
      self.held.local()
   }

   pub fn typed(&mut self, text: &str) -> Result<(), UiError> {
      if !self.hidden {
         // The box shows what is typed, so it is read as a whole.
         self.held = DateTimePicker::default();
         if let Some(local) = parse(text) {
            self.held.set_local(local);
         }
         return Ok(());
      }
      if self.held.typed(text) {
         self.keys.set_input(DateTimePicker::EMPTY);
      }
      self.draw()
   }

   /// A press outside the popup.
   pub fn left(&mut self) -> Result<(), UiError> {
      self.held.press(Press::Outside, 0, now());
      self.draw()
   }

   pub fn pressed(&mut self, tag: u32) -> Result<(), UiError> {
      let press = match tag {
         DAY.. => Press::Day(u64::from(tag - DAY)),
         MINUTE.. => Press::Minute(u64::from(tag - MINUTE)),
         HOUR.. => Press::Hour(u64::from(tag - HOUR)),
         _ => {
            match tag.saturating_sub(PICKER) {
               OPEN => Press::Open,
               EARLIER => Press::Earlier,
               LATER => Press::Later,
               CLEARED => Press::Clear,
               TODAY => Press::Today,
               MORNING => Press::Afternoon(false),
               AFTERNOON => Press::Afternoon(true),
               at => {
                  let part = at
                     .checked_sub(PARTS)
                     .and_then(|at| Part::ALL.get(usize::try_from(at).ok()?));
                  let Some(part) = part else {
                     return Ok(());
                  };
                  Press::Part(*part)
               },
            }
         },
      };
      self.held.press(press, local_now(), now());
      if matches!(press, Press::Part(_)) {
         self.keys.set_input(DateTimePicker::EMPTY);
         // Without the keys there, the popup still picks.
         let _ = self.keys.focus_input();
      }
      self.draw()
   }

   fn draw(&mut self) -> Result<(), UiError> {
      if !self.hidden {
         return Ok(());
      }
      let parts = self.draw_parts()?;
      self.field.insert(&parts, self.parts.as_ref());
      if let Some(old) = self.parts.take() {
         self.field.remove(&old);
      }
      self.parts = Some(parts);
      match self.popup.take() {
         Some(popup) if !self.held.is_open() => self.field.remove(&popup.root),
         Some(mut popup) => {
            let month = self.draw_month()?;
            popup.columns.insert(&month, Some(&popup.month));
            popup.columns.remove(&popup.month);
            popup.month = month;
            self.mark_times(&mut popup.times)?;
            self.popup = Some(popup);
         },
         None if self.held.is_open() => {
            let popup = self.draw_popup()?;
            self.field.insert(&popup.root, None);
            self.popup = Some(popup);
         },
         None => {},
      }
      Ok(())
   }

   /// Shows which of `times` are picked now.
   fn mark_times(&self, times: &mut [Time]) -> Result<(), UiError> {
      for part in [Part::Hour, Part::Minute, Part::Half] {
         let now = self.held.column(part);
         for time in times.iter_mut().filter(|time| time.part == part) {
            let Some((_, text, picked)) = now.iter().find(|known| known.0 == time.value) else {
               continue;
            };
            if time.picked != *picked {
               time.around.update_box(&cell(TIME, *picked))?;
               time.words.update_label(&words_of(text, 14, 400, color(*picked)))?;
               time.picked = *picked;
            }
         }
      }
      Ok(())
   }

   fn draw_parts(&self) -> Result<Node, UiError> {
      let row = Node::create_box(0, &BoxStyle {
         fill: false,
         ..LINE
      })?;
      for (tag, part) in (PICKER + PARTS..).zip(Part::ALL) {
         let (text, _) = self.held.text(part);
         let active = self.held.active() == Some(part);
         row.insert(
            &around(
               tag,
               &BoxStyle {
                  fill: false,
                  padding: (1, 0),
                  radius: 2,
                  background: active.then(|| "background-brand".to_owned()),
                  pressable: true,
                  ..LINE
               },
               &[&label(&text, 16, 400, color(active))?],
            )?,
            None,
         );
         if !part.after().is_empty() {
            row.insert(&label(part.after(), 16, 400, "text-default")?, None);
         }
      }
      let open = around(
         PICKER + OPEN,
         &BoxStyle {
            fill: false,
            pressable: true,
            ..LINE
         },
         &[&icon(CALENDAR, 16, 1.0)?],
      )?;
      around(
         0,
         &BoxStyle {
            justify: Justify::Between,
            ..LINE
         },
         &[&row, &open],
      )
   }

   fn draw_popup(&self) -> Result<Popup, UiError> {
      let month = self.draw_month()?;
      let (row, times) = self.draw_times()?;
      let columns = around(
         0,
         &BoxStyle {
            fill: false,
            gap: 8,
            align: Align::Start,
            ..LINE
         },
         &[&month, &row],
      )?;
      let root = around(
         PICKER + POPUP,
         &BoxStyle {
            fill: false,
            padding: (8, 8),
            background: Some("background-surface-high".to_owned()),
            border: Some("border-subtle".to_owned()),
            border_width: 1,
            radius: 8,
            ..COLUMN
         },
         &[&columns],
      )?;
      root.set_layer(Some(Layer {
         top:    Some(44),
         right:  None,
         bottom: None,
         left:   Some(0),
         floats: true,
      }))?;
      Ok(Popup {
         root,
         columns,
         month,
         times,
      })
   }

   fn draw_month(&self) -> Result<Node, UiError> {
      let across = CELL * 7;
      let wide = BoxStyle {
         fill: false,
         width: Some(across),
         ..LINE
      };
      let turn = |tag: u32, svg: &str| {
         around(
            PICKER + tag,
            &BoxStyle {
               fill: false,
               justify: Justify::Center,
               width: Some(HIGH),
               height: Some(HIGH),
               radius: 4,
               hover: Some(hover()),
               pressable: true,
               ..LINE
            },
            &[&icon(svg, 16, 1.0)?],
         )
      };
      let head = around(
         0,
         &BoxStyle {
            justify: Justify::Between,
            height: Some(HIGH),
            ..wide.clone()
         },
         &[
            &label(&self.held.title(), 14, 600, "text-strong")?,
            &around(
               0,
               &BoxStyle {
                  fill: false,
                  ..LINE
               },
               &[&turn(EARLIER, UP)?, &turn(LATER, DOWN)?],
            )?,
         ],
      )?;
      let month = around(
         0,
         &BoxStyle {
            fill: false,
            width: Some(across),
            ..COLUMN
         },
         &[&head],
      )?;
      let week = Node::create_box(0, &wide)?;
      for day in WEEK {
         week.insert(
            &around(
               0,
               &BoxStyle {
                  fill: false,
                  justify: Justify::Center,
                  width: Some(CELL),
                  height: Some(HIGH),
                  ..LINE
               },
               &[&label(day, 12, 500, "text-muted")?],
            )?,
            None,
         );
      }
      month.insert(&week, None);
      // The original takes the time in UTC for the earliest local one.
      let days = self.held.grid(local_now(), now());
      for days in days.chunks(7) {
         let week = Node::create_box(0, &wide)?;
         for day in days {
            let tag = DAY + u32::try_from(day.at).unwrap_or(0);
            let mut style = cell(CELL, day.picked);
            if day.today {
               style.border = Some("background-brand".to_owned());
               style.border_width = 1;
            }
            if day.past {
               style.hover = None;
               style.pressable = false;
               style.opacity = 0.4;
            } else if !day.inside {
               style.opacity = 0.6;
            }
            let text = label(&day.day.to_string(), 14, 400, color(day.picked))?;
            week.insert(&around(tag, &style, &[&text])?, None);
         }
         month.insert(&week, None);
      }
      let link = |tag: u32, text: &str| {
         around(
            PICKER + tag,
            &BoxStyle {
               fill: false,
               padding: (8, 0),
               height: Some(HIGH),
               radius: 4,
               hover: Some(hover()),
               pressable: true,
               ..LINE
            },
            &[&label(text, 14, 500, "text-link")?],
         )
      };
      month.insert(
         &around(
            0,
            &BoxStyle {
               justify: Justify::Between,
               ..wide
            },
            &[&link(CLEARED, "Clear")?, &link(TODAY, "Today")?],
         )?,
         None,
      );
      Ok(month)
   }

   fn draw_times(&self) -> Result<(Node, Vec<Time>), UiError> {
      let mut times = Vec::new();
      let row = Node::create_box(0, &BoxStyle {
         fill: false,
         gap: 4,
         align: Align::Start,
         ..LINE
      })?;
      for (part, first) in [
         (Part::Hour, HOUR),
         (Part::Minute, MINUTE),
         (Part::Half, PICKER + MORNING),
      ] {
         let list = Node::create_box(0, &BoxStyle {
            fill: false,
            width: Some(TIME),
            ..COLUMN
         })?;
         for (value, text, picked) in self.held.column(part) {
            let tag = first + u32::try_from(value).unwrap_or(0);
            let words = label(&text, 14, 400, color(picked))?;
            let shown = around(tag, &cell(TIME, picked), &[&words])?;
            list.insert(&shown, None);
            times.push(Time {
               part,
               value,
               picked,
               around: shown,
               words,
            });
         }
         let scroll = Node::create(
            0,
            &Component::Scroll(Scroll {
               max_height: Some(WEEKS + HIGH * 2),
               columns:    1,
            }),
         )?;
         scroll.insert(&list, None);
         row.insert(
            &around(
               0,
               &BoxStyle {
                  fill: false,
                  width: Some(TIME + 8),
                  ..COLUMN
               },
               &[&scroll],
            )?,
            None,
         );
      }
      Ok((row, times))
   }
}
