//! The dialog that lists a voice channel's log.

use crate::{
   icons,
   log::{
      App,
      Entry,
      Log,
      What,
   },
   sunbird::plugin::{
      host::local_offset,
      types::Icon,
      ui::{
         Align,
         BoxHover,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Dialog,
         DialogSize,
         Image,
         Justify,
         Label,
         Mounted,
         Node,
         Scroll,
         Space,
         Stack,
         UiError,
         open_dialog,
      },
   },
};

const CDN: &str = "https://cdn.discordapp.com";
const EMPTY: &str = "No logs to display.";

pub const ROOT: u32 = 1;
pub const CLEAR: u32 = 2;
const PLAIN: u32 = 3;
/// From here on, a tag is a [`Press`] on one of the log's entries.
const PRESSES: u32 = 16;

#[derive(Clone, Copy)]
pub enum Press {
   Profile,
   Play,
   Save,
   Activity,
}

const KINDS: [Press; 4] = [Press::Profile, Press::Play, Press::Save, Press::Activity];

impl Press {
   fn on(self, entry: usize) -> u32 {
      u32::try_from(entry * KINDS.len() + self as usize)
         .map_or(PLAIN, |at| PRESSES.saturating_add(at))
   }

   /// The press `tag` stands for and the entry it is on.
   pub fn read(tag: u32) -> Option<(Self, usize)> {
      let at = usize::try_from(tag.checked_sub(PRESSES)?).ok()?;
      Some((KINDS[at % KINDS.len()], at / KINDS.len()))
   }
}

const COLUMN: BoxStyle = BoxStyle {
   row:          false,
   gap:          0,
   align:        Align::Start,
   justify:      Justify::Start,
   wrap:         false,
   fill:         false,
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

fn plain(style: BoxStyle) -> Result<Node, UiError> {
   Node::create_box(PLAIN, &style)
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(PLAIN, &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
}

fn pressable(tag: u32, child: &Node, dims: bool) -> Result<Node, UiError> {
   let node = Node::create_box(tag, &BoxStyle {
      hover: dims.then_some(BoxHover {
         background: None,
         border:     None,
         opacity:    0.8,
      }),
      pressable: true,
      ..COLUMN
   })?;
   node.insert(child, None);
   Ok(node)
}

fn icon_button(tag: u32, tooltip: &str, icon: &str) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label:    tooltip.to_owned(),
         icon:     Some(Icon::Svg(icon.to_owned())),
         style:    ButtonStyle::Icon,
         active:   false,
         disabled: false,
      }),
   )
}

/// Milliseconds since 1970 on the user's clock.
fn local(at: u64) -> u64 {
   at.saturating_add_signed(i64::from(local_offset(at).unwrap_or(0)) * 1000)
}

const fn day(at: u64) -> u64 {
   at / 86_400_000
}

/// Day `days` after 1970, like "Fri Dec 25 2026".
fn date(days: u64) -> String {
   const WEEK: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
   const MONTHS: [&str; 12] = [
      "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec", "Jan", "Feb",
   ];
   // Years begin in March here, so a leap day is the last one.
   let from = days + 719_468;
   let (era, rest) = (from / 146_097, from % 146_097);
   let year = (rest - rest / 1460 + rest / 36_524 - rest / 146_096) / 365;
   let rest = rest - (365 * year + year / 4 - year / 100);
   let month = (5 * rest + 2) / 153;
   let date = rest - (153 * month + 2) / 5 + 1;
   let year = era * 400 + year + u64::from(month >= 10);
   format!(
      "{} {} {date:02} {year}",
      WEEK[(days % 7) as usize],
      MONTHS[month as usize]
   )
}

fn clock(at: u64) -> String {
   let minutes = at / 60_000 % 1440;
   let (hour, minute) = (minutes / 60, minutes % 60);
   let half = if hour < 12 { "AM" } else { "PM" };
   format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1)
}

/// How far into the call that began at `started` it was, none before it.
fn elapsed(started: Option<u64>, at: u64) -> Option<String> {
   let minutes = at.checked_sub(started?)? / 60_000;
   Some(match (minutes / 60, minutes % 60) {
      (0, 0) => "start of call".to_owned(),
      (0, minutes) => format!("{minutes}m into the call"),
      (hours, minutes) => format!("{hours}h {minutes}m into the call"),
   })
}

fn describe(what: &What) -> String {
   let pick = |on: bool, yes: &str, no: &str| if on { yes.to_owned() } else { no.to_owned() };
   let name = |app: &App| app.name.clone().unwrap_or_else(|| "an activity".to_owned());
   match what {
      What::Join => "Joined the channel".to_owned(),
      What::Leave => "Left the channel".to_owned(),
      What::Move { away } => {
         pick(
            *away,
            "Moved to another channel",
            "Moved from another channel",
         )
      },
      What::Sound { .. } => "Played a soundboard sound".to_owned(),
      What::Mute(on) => pick(*on, "Server muted", "Server unmuted"),
      What::Deafen(on) => pick(*on, "Server deafened", "Server undeafened"),
      What::Video(on) => pick(*on, "Turned on camera", "Turned off camera"),
      What::Stream(on) => pick(*on, "Started screensharing", "Stopped screensharing"),
      What::Activity(app) => format!("Started {}", name(app)),
      What::ActivityStop(app) => format!("Stopped {}", name(app)),
   }
}

fn sign(what: &What) -> Result<Node, UiError> {
   if let What::Activity(app) | What::ActivityStop(app) = what
      && let Some(icon) = &app.icon
   {
      let picture = Component::Image(Image {
         url:    format!("{CDN}/app-icons/{}/{icon}.png?size=64", app.id),
         width:  20,
         height: 20,
      });
      if let Ok(node) = Node::create(PLAIN, &picture) {
         return Ok(node);
      }
   }
   let (icon, color) = icons::of(what);
   let node = Node::create(PLAIN, &Component::Icon(Icon::Svg(icon)))?;
   let _ = node.set_icon_color(Some(color));
   Ok(node)
}

pub struct View {
   _mounted:    Mounted,
   pub channel: u64,
   pub guild:   Option<u64>,
   scroll:      Node,
   list:        Node,
   drawn:       usize,
   day:         Option<u64>,
   started:     Option<u64>,
}

impl View {
   pub fn open(channel: u64, guild: Option<u64>, name: &str, log: &Log) -> Result<Self, UiError> {
      let scroll = Node::create(
         ROOT,
         &Component::Scroll(Scroll {
            max_height: Some(10_000),
            columns:    1,
         }),
      )?;
      let footer = Node::create(
         PLAIN,
         &Component::Row(Stack {
            gap:   Space::Sm,
            align: Align::Center,
            wrap:  false,
         }),
      )?;
      let clear = Node::create(
         CLEAR,
         &Component::Button(Button {
            label:    "Clear logs".to_owned(),
            icon:     None,
            style:    ButtonStyle::Danger,
            active:   true,
            disabled: false,
         }),
      )?;
      footer.insert(&clear, None);
      let list = Self::empty_list()?;
      scroll.insert(&list, None);
      let mounted = open_dialog(
         &Dialog {
            title:    format!("{name} logs"),
            subtitle: None,
            size:     DialogSize::Large,
         },
         &scroll,
         Some(&footer),
      )?;
      let mut view = Self {
         _mounted: mounted,
         channel,
         guild,
         scroll,
         list,
         drawn: 0,
         day: None,
         started: log.started,
      };
      view.draw(log)?;
      Ok(view)
   }

   fn empty_list() -> Result<Node, UiError> {
      plain(BoxStyle {
         align: Align::Stretch,
         fill: true,
         padding: (0, 8),
         ..COLUMN
      })
   }

   /// Draws what `log` has since the last time, or all of it when it lost
   /// some or the call it counts from is another one.
   pub fn draw(&mut self, log: &Log) -> Result<(), UiError> {
      let entries = log.of(self.channel);
      if self.drawn == 0 || entries.len() < self.drawn || log.started != self.started {
         self.scroll.remove(&self.list);
         self.list = Self::empty_list()?;
         self.scroll.insert(&self.list, None);
         self.started = log.started;
         self.drawn = 0;
         self.day = None;
      }
      if entries.is_empty() {
         let empty = plain(BoxStyle {
            justify: Justify::Center,
            fill: true,
            padding: (32, 48),
            ..ROW
         })?;
         empty.insert(&label(EMPTY, 14, 400, "text-muted")?, None);
         self.list.insert(&empty, None);
         return Ok(());
      }
      for (at, entry) in entries.iter().enumerate().skip(self.drawn) {
         let day = day(local(entry.at));
         if self.day.replace(day) != Some(day) {
            self.list.insert(&Self::separator(day)?, None);
         }
         self.list.insert(&self.row(at, entry, log)?, None);
      }
      self.drawn = entries.len();
      Ok(())
   }

   fn separator(day: u64) -> Result<Node, UiError> {
      let row = plain(BoxStyle {
         gap: 8,
         justify: Justify::Center,
         fill: true,
         padding: (16, 8),
         ..ROW
      })?;
      let line = || {
         plain(BoxStyle {
            fill: true,
            height: Some(1),
            background: Some("border-subtle".to_owned()),
            ..COLUMN
         })
      };
      row.insert(&line()?, None);
      row.insert(
         &label(&date(day).to_uppercase(), 12, 700, "text-muted")?,
         None,
      );
      row.insert(&line()?, None);
      Ok(row)
   }

   fn avatar(&self, log: &Log, user: u64) -> String {
      let server = self.guild.and_then(|guild| {
         let hash = log.server_art.get(&(guild, user))?;
         Some(format!(
            "{CDN}/guilds/{guild}/users/{user}/avatars/{hash}.webp?size=128"
         ))
      });
      server
         .or_else(|| {
            let hash = log.people.get(&user)?.avatar.as_ref()?;
            Some(format!("{CDN}/avatars/{user}/{hash}.webp?size=128"))
         })
         .unwrap_or_else(|| format!("{CDN}/embed/avatars/{}.png", (user >> 22) % 6))
   }

   fn row(&self, at: usize, entry: &Entry, log: &Log) -> Result<Node, UiError> {
      let row = plain(BoxStyle {
         gap: 12,
         fill: true,
         padding: (16, 8),
         radius: 4,
         hover: Some(BoxHover {
            background: Some("background-modifier-hover".to_owned()),
            border:     None,
            opacity:    1.0,
         }),
         ..ROW
      })?;
      let times = plain(BoxStyle {
         align: Align::End,
         min_width: Some(72),
         ..COLUMN
      })?;
      times.insert(
         &label(&clock(local(entry.at)), 12, 400, "text-muted")?,
         None,
      );
      if let Some(elapsed) = elapsed(log.started, entry.at) {
         times.insert(&label(&elapsed, 10, 400, "text-muted")?, None);
      }
      row.insert(&times, None);
      row.insert(&sign(&entry.what)?, None);
      let profile = Press::Profile.on(at);
      let name = log
         .people
         .get(&entry.user)
         .and_then(|person| person.name.as_deref())
         .unwrap_or("Unknown");
      if let Ok(avatar) = Node::create_avatar(PLAIN, &self.avatar(log, entry.user), 32) {
         let avatar = pressable(profile, &avatar, true)?;
         let _ = avatar.set_tooltip(Some(name));
         row.insert(&avatar, None);
      }
      let content = plain(BoxStyle { gap: 2, ..COLUMN })?;
      let shown = label(name, 14, 600, "text-strong")?;
      let _ = shown.set_hover_underline(true);
      content.insert(&pressable(profile, &shown, false)?, None);
      content.insert(&Self::line(at, entry)?, None);
      row.insert(&content, None);
      Ok(row)
   }

   fn line(at: usize, entry: &Entry) -> Result<Node, UiError> {
      let line = plain(BoxStyle { gap: 6, ..ROW })?;
      if let What::Sound {
         emoji: Some(emoji), ..
      } = &entry.what
      {
         let node = match emoji.id {
            Some(id) => {
               Node::create(
                  PLAIN,
                  &Component::Image(Image {
                     url:    format!("{CDN}/emojis/{id}.png?size=32"),
                     width:  16,
                     height: 16,
                  }),
               )?
            },
            None => label(&emoji.name, 14, 400, "text-default")?,
         };
         line.insert(&node, None);
      }
      line.insert(
         &label(&describe(&entry.what), 13, 400, "text-subtle")?,
         None,
      );
      let actions = plain(BoxStyle {
         gap: 4,
         padding: (4, 0),
         ..ROW
      })?;
      match &entry.what {
         What::Sound { .. } => {
            actions.insert(
               &icon_button(Press::Play.on(at), "Play sound", icons::PLAY)?,
               None,
            );
            actions.insert(
               &icon_button(Press::Save.on(at), "Save sound", icons::SAVE)?,
               None,
            );
         },
         What::Activity(_) | What::ActivityStop(_) => {
            actions.insert(
               &icon_button(Press::Activity.on(at), "View activity", icons::VIEW)?,
               None,
            );
         },
         _ => return Ok(line),
      }
      line.insert(&actions, None);
      Ok(line)
   }
}
