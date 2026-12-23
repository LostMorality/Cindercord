//! One logged message drawn as the original's `MessagePreview` draws it, and
//! the names, colors and places it shows, read from Discord's cache.

use std::collections::{
   HashMap,
   HashSet,
};

use crate::{
   Change,
   DISCORD_EPOCH,
   DeleteStyle,
   Entry,
   Hook,
   cell_text,
   rows,
   sunbird::plugin::{
      host::{
         local_offset,
         now,
      },
      json::{
         Kind,
         Value,
      },
      types::Icon,
      ui::{
         Align,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Image,
         Justify,
         Label,
         Node,
         UiError,
      },
   },
};

/// Discord's `status-danger`, which the original's red text is.
const DANGER: &str = "status-danger";
/// The original's overlay, Discord's red-430 at 15%.
const OVERLAY: &str = "#f0474726";
const FILE_ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M6 1h7v6a2 2 0 0 0 2 2h6v11a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3V4a3 3 0 0 1 3-3Zm9 .6L20.4 7H15V1.6Z"/></svg>"##;
/// Discord's largest picture in a message.
const PICTURE: (f64, f64) = (550.0, 350.0);
const EMBED_PICTURE: (f64, f64) = (400.0, 300.0);
/// Cache keys read in one query, under SQLite's own limit on arguments.
const KEYS: usize = 400;
const DM: u64 = 1;
const GROUP_DM: u64 = 3;

pub const ROW_BOX: BoxStyle = BoxStyle {
   row:          true,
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

pub const COLUMN_BOX: BoxStyle = BoxStyle {
   row: false,
   align: Align::Stretch,
   ..ROW_BOX
};

#[derive(Default)]
struct Channel {
   name:  Option<String>,
   kind:  u64,
   guild: Option<u64>,
}

#[derive(Default)]
struct Member {
   nick:  Option<String>,
   /// `#rrggbb` of the highest role with a color.
   color: Option<String>,
}

/// What Discord's cache says about the places and people of the logs.
#[derive(Default)]
pub struct Places {
   channels: HashMap<u64, Channel>,
   guilds:   HashMap<u64, String>,
   members:  HashMap<(u64, u64), Member>,
}

fn marks(count: usize) -> String {
   vec!["?"; count].join(",")
}

fn number(text: Option<String>) -> Option<u64> {
   text?.parse().ok()
}

/// A role's color and place in its server's list.
fn role_colors(guild: &Value) -> HashMap<u64, (u64, String)> {
   // Phoenix keeps a server's roles as a list or by id.
   let roles = match guild.kind() {
      Kind::Object => guild.entries().into_iter().map(|(_, role)| role).collect(),
      _ => guild.items(),
   };
   roles
      .into_iter()
      .filter_map(|role| {
         let color = role.get("color")?.unsigned().filter(|color| *color != 0)?;
         let at = role
            .get("position")
            .and_then(|at| at.unsigned())
            .unwrap_or(0);
         Some((
            role.get("id")?.unsigned()?,
            (at, format!("#{:06x}", color & 0xFF_FFFF)),
         ))
      })
      .collect()
}

impl Places {
   /// Reads the places and people of `entries`.
   pub async fn read(entries: Vec<(Option<u64>, Option<u64>, Option<u64>)>) -> Self {
      let mut places = Self::default();
      let channels: HashSet<u64> = entries
         .iter()
         .filter_map(|(channel, ..)| *channel)
         .collect();
      let channels: Vec<u64> = channels.into_iter().collect();
      for part in channels.chunks(KEYS) {
         // A channel's key starts with its server's id, which old logs don't
         // always know.
         let query = format!(
            "SELECT k, json_extract(CAST(v AS TEXT), '$.name'), json_extract(CAST(v AS TEXT), \
             '$.type') || '' FROM channels WHERE substr(k, -20) IN ({})",
            marks(part.len())
         );
         for row in rows(query, part.iter().map(|id| format!("{id:020}")).collect()).await {
            let Some((guild, id)) = cell_text(row.first()).and_then(|key| {
               let (guild, id) = key.split_once(':')?;
               Some((guild.parse::<u64>().ok()?, id.parse::<u64>().ok()?))
            }) else {
               continue;
            };
            places.channels.insert(id, Channel {
               name:  cell_text(row.get(1)),
               kind:  number(cell_text(row.get(2))).unwrap_or(0),
               guild: (guild != 0).then_some(guild),
            });
         }
      }
      let people: HashSet<(u64, u64)> = entries
         .iter()
         .filter_map(|(channel, guild, author)| {
            let known = channel.and_then(|id| places.channels.get(&id)?.guild);
            Some((guild.or(known)?, (*author)?))
         })
         .collect();
      let guilds: HashSet<u64> = people.iter().map(|(guild, _)| *guild).collect();
      let mut colors = HashMap::new();
      for part in guilds.into_iter().collect::<Vec<_>>().chunks(KEYS) {
         let query = format!(
            "SELECT k, json_extract(CAST(v AS TEXT), '$.properties.name'), json_extract(CAST(v AS \
             TEXT), '$.roles') FROM guilds WHERE k IN ({})",
            marks(part.len())
         );
         for row in rows(query, part.iter().map(|id| format!("{id:020}")).collect()).await {
            let Some(id) = number(cell_text(row.first())) else {
               continue;
            };
            if let Some(name) = cell_text(row.get(1)) {
               places.guilds.insert(id, name);
            }
            if let Some(roles) = cell_text(row.get(2)).as_deref().and_then(Value::parse) {
               colors.insert(id, role_colors(&roles));
            }
         }
      }
      for part in people.into_iter().collect::<Vec<_>>().chunks(KEYS) {
         let query = format!(
            "SELECT k, json_extract(CAST(v AS TEXT), '$.nick'), json_extract(CAST(v AS TEXT), \
             '$.roles') FROM members WHERE k IN ({})",
            marks(part.len())
         );
         let keys = part
            .iter()
            .map(|(guild, user)| format!("{guild:020}:{user:020}"))
            .collect();
         for row in rows(query, keys).await {
            let Some((guild, user)) = cell_text(row.first()).and_then(|key| {
               let (guild, user) = key.split_once(':')?;
               Some((guild.parse::<u64>().ok()?, user.parse::<u64>().ok()?))
            }) else {
               continue;
            };
            let roles = cell_text(row.get(2))
               .as_deref()
               .and_then(Value::parse)
               .map(|roles| roles.items())
               .unwrap_or_default();
            let color = colors.get(&guild).and_then(|colors| {
               roles
                  .iter()
                  .filter_map(|role| colors.get(&role.unsigned()?))
                  .max_by_key(|(at, _)| *at)
                  .map(|(_, color)| color.clone())
            });
            places.members.insert((guild, user), Member {
               nick: cell_text(row.get(1)),
               color,
            });
         }
      }
      places
   }

   pub fn guild_of(&self, entry: &Entry) -> Option<u64> {
      entry
         .guild
         .or_else(|| self.channels.get(&entry.channel?)?.guild)
   }

   pub fn channel_named(&self, entry: &Entry, wanted: &str) -> bool {
      entry
         .channel
         .and_then(|id| self.channels.get(&id)?.name.as_deref())
         .is_some_and(|name| name.to_lowercase().contains(wanted))
   }

   pub fn guild_named(&self, entry: &Entry, wanted: &str) -> bool {
      self
         .guild_of(entry)
         .and_then(|id| self.guilds.get(&id))
         .is_some_and(|name| name.to_lowercase().contains(wanted))
   }

   /// The original's "From" line, or `None` where Discord knows no name for the
   /// place.
   fn from(&self, entry: &Entry, author: Option<&str>) -> Option<String> {
      let channel = self.channels.get(&entry.channel?)?;
      let name = channel.name.as_deref();
      match channel.kind {
         DM => Some(format!("From {}'s DMs", author?)),
         GROUP_DM => Some(format!("From {} Group DM", name?)),
         _ => {
            Some(format!(
               "From {} in {}",
               name?,
               self.guilds.get(&self.guild_of(entry)?)?
            ))
         },
      }
   }
}

/// Who wrote a message, from its saved copy.
#[derive(Clone, Default)]
pub struct Author {
   pub username: Option<String>,
   pub global:   Option<String>,
   avatar:       Option<String>,
   spot:         u64,
}

impl Author {
   pub fn of(message: Option<&Value>) -> Self {
      let Some(author) = message.and_then(|message| message.get("author")) else {
         return Self::default();
      };
      let text = |key: &str| {
         author
            .get(key)
            .and_then(|value| value.text())
            .filter(|text| !text.is_empty())
      };
      let spot = text("discriminator")
         .and_then(|tag| tag.parse::<u64>().ok())
         .filter(|tag| *tag != 0)
         .map(|tag| tag % 5);
      Self {
         username: text("username"),
         global:   text("global_name"),
         avatar:   text("avatar"),
         spot:     spot.unwrap_or(u64::MAX),
      }
   }

   pub fn name(&self) -> Option<&str> {
      self.global.as_deref().or(self.username.as_deref())
   }

   fn picture(&self, id: u64) -> String {
      match &self.avatar {
         Some(hash) => format!("https://cdn.discordapp.com/avatars/{id}/{hash}.webp?size=80"),
         None => {
            let spot = if self.spot == u64::MAX {
               (id >> 22) % 6
            } else {
               self.spot
            };
            format!("https://cdn.discordapp.com/embed/avatars/{spot}.png")
         },
      }
   }
}

/// When message `id` was sent.
pub fn sent(id: u64) -> u64 {
   (id >> 22) + DISCORD_EPOCH
}

pub fn civil(ms: u64) -> (i64, i64, i64, i64) {
   let offset = i64::from(local_offset(ms).unwrap_or(0));
   let secs = i64::try_from(ms / 1000).unwrap_or(i64::MAX / 2) + offset;
   let days = secs.div_euclid(86_400);
   let of_day = secs.rem_euclid(86_400);
   let z = days + 719_468;
   let era = z.div_euclid(146_097);
   let doe = z - era * 146_097;
   let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let day = doy - (153 * mp + 2) / 5 + 1;
   let month = if mp < 10 { mp + 3 } else { mp - 9 };
   let year = yoe + era * 400 + i64::from(month <= 2);
   (year, month, day, of_day)
}

/// `ms` in the device's time zone as Discord writes a message's time: `10:55
/// AM` today, `Yesterday at 10:55 AM`, and `12/11/26, 10:55 AM` before that.
pub fn time(ms: u64) -> String {
   let (year, month, day, of_day) = civil(ms);
   let (hour, minute) = (of_day / 3600, of_day / 60 % 60);
   let half = if hour < 12 { "AM" } else { "PM" };
   let clock = format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1);
   let on = |ms: u64| {
      let (year, month, day, _) = civil(ms);
      (year, month, day)
   };
   let today = now();
   // From noon, so an hour a clock change adds or takes stays on that day.
   let noon = today
      .saturating_sub(u64::try_from(civil(today).3).unwrap_or(0) * 1000)
      .saturating_add(43_200_000);
   if on(today) == (year, month, day) {
      clock
   } else if on(noon.saturating_sub(86_400_000)) == (year, month, day) {
      format!("Yesterday at {clock}")
   } else {
      format!("{month}/{day}/{:02}, {clock}", year.rem_euclid(100))
   }
}

pub fn put(style: BoxStyle) -> Result<Node, UiError> {
   Node::create_box(Hook::LogsStatic.into(), &style)
}

pub fn label(text: &str, size: u32, weight: u32, color: Option<&str>) -> Result<Node, UiError> {
   Node::create_label(Hook::LogsStatic.into(), &Label {
      text: text.to_owned(),
      size,
      weight,
      color: color.map(str::to_owned),
      opacity: 1.0,
      clip: false,
   })
}

/// Muted text on the line that larger text beside it stands on.
fn small(text: &str, size: u32, weight: u32, red: Option<&str>) -> Result<Node, UiError> {
   let raised = put(BoxStyle {
      margin: (0, (16 - size) / 2),
      ..ROW_BOX
   })?;
   raised.insert(
      &label(text, size, weight, Some(red.unwrap_or("text-muted")))?,
      None,
   );
   Ok(raised)
}

fn text(value: &str, red: Option<&str>) -> Result<Node, UiError> {
   Node::create_message_text(Hook::LogsStatic.into(), value, red, None)
}

/// `width` by `height` shrunk into `room`, or `None` for no size.
fn fit(width: f64, height: f64, room: (f64, f64)) -> Option<(u32, u32)> {
   if !(width >= 1.0 && height >= 1.0) {
      return None;
   }
   let scale = (room.0 / width).min(room.1 / height).min(1.0);
   // Bounded by `room`, so neither cast can lose anything but the fraction.
   Some((
      (width * scale).round().max(1.0) as u32,
      (height * scale).round().max(1.0) as u32,
   ))
}

fn text_of(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

/// The picture `value` describes, from the `copy` kept of it, or else asked of
/// Discord's proxy at the size it is drawn.
fn picture(value: &Value, room: (f64, f64), still: bool, copy: Option<&String>) -> Option<Node> {
   let side = |key: &str| value.get(key).and_then(|side| side.number()).unwrap_or(0.0);
   let (width, height) = fit(side("width"), side("height"), room)?;
   let url = match text_of(value, "proxy_url") {
      _ if copy.is_some() => copy?.clone(),
      Some(url) => {
         let join = if url.contains('?') { '&' } else { '?' };
         let still = if still { "&format=webp" } else { "" };
         let (width, height) = (width * 2, height * 2);
         format!("{url}{join}width={width}&height={height}{still}")
      },
      None if still => return None,
      None => text_of(value, "url")?,
   };
   Node::create(
      Hook::LogsStatic.into(),
      &Component::Image(Image { url, width, height }),
   )
   .ok()
}

/// Whether an attachment was sent as a spoiler.
fn spoiler(attachment: &Value) -> bool {
   const IS_SPOILER: u64 = 1 << 3;
   attachment
      .get("flags")
      .and_then(|flags| flags.unsigned())
      .is_some_and(|flags| flags & IS_SPOILER != 0)
      || text_of(attachment, "filename").is_some_and(|name| name.starts_with("SPOILER_"))
}

/// A spoiler's picture before it is opened: its size, and Discord's word on it.
fn concealed(attachment: &Value, index: u32) -> Option<Node> {
   let side = |key: &str| {
      attachment
         .get(key)
         .and_then(|side| side.number())
         .unwrap_or(0.0)
   };
   let (width, height) = fit(side("width"), side("height"), PICTURE)?;
   let cover = Node::create_box(Hook::LogsRow(index, OPEN_SPOILERS).into(), &BoxStyle {
      width: Some(width.max(90)),
      height: Some(height.max(40)),
      align: Align::Center,
      justify: Justify::Center,
      background: Some("background-secondary".to_owned()),
      radius: 8,
      pressable: true,
      ..ROW_BOX
   })
   .ok()?;
   cover.insert(&label("SPOILER", 15, 700, Some("text-default")).ok()?, None);
   Some(cover)
}

fn size(bytes: f64) -> String {
   let mut left = bytes;
   for unit in ["bytes", "KB", "MB"] {
      if left < 1024.0 {
         return if unit == "bytes" {
            format!("{left} {unit}")
         } else {
            format!("{left:.2} {unit}")
         };
      }
      left /= 1024.0;
   }
   format!("{left:.2} GB")
}

/// Discord's card for a file it shows no picture of.
fn file(name: &str, bytes: Option<f64>, red: Option<&str>) -> Result<Node, UiError> {
   let card = put(BoxStyle {
      gap: 8,
      align: Align::Center,
      width: Some(400),
      padding: (16, 12),
      background: Some("background-secondary".to_owned()),
      border: Some("border-subtle".to_owned()),
      border_width: 1,
      radius: 8,
      ..ROW_BOX
   })?;
   let icon = Component::Icon(Icon::Svg(FILE_ICON.to_owned()));
   card.insert(&Node::create(Hook::LogsStatic.into(), &icon)?, None);
   let words = put(BoxStyle {
      fill: true,
      ..COLUMN_BOX
   })?;
   words.insert(
      &label(name, 16, 400, Some(red.unwrap_or("text-link")))?,
      None,
   );
   if let Some(bytes) = bytes {
      words.insert(
         &label(&size(bytes), 12, 400, Some(red.unwrap_or("text-muted")))?,
         None,
      );
   }
   card.insert(&words, None);
   Ok(card)
}

fn attachments(log: &Shown<'_>, red: Option<&str>, index: u32) -> Vec<Node> {
   let (entry, message, copies) = (log.entry, log.message, log.copies);
   let sent = message
      .and_then(|message| message.get("attachments"))
      .map(|list| list.items())
      .unwrap_or_default();
   let mut drawn: Vec<Node> = sent
      .iter()
      .filter_map(|attachment| {
         let kind = text_of(attachment, "content_type").unwrap_or_default();
         let copy = attachment
            .get("id")
            .and_then(|id| copies.get(&id.unsigned()?));
         let shown = if !log.opened && spoiler(attachment) {
            concealed(attachment, index)
         } else {
            picture(attachment, PICTURE, kind.starts_with("video"), copy)
         };
         let bytes = attachment.get("size").and_then(|size| size.number());
         shown.or_else(|| file(&text_of(attachment, "filename")?, bytes, red).ok())
      })
      .collect();
   // A copy kept by an older version names its files and nothing else.
   if sent.is_empty() {
      let names = entry.attachments.iter();
      drawn.extend(names.filter_map(|attachment| file(&attachment.filename, None, red).ok()));
   }
   drawn
}

/// An embed as Discord's card. A bare picture has no card.
fn embed(value: &Value, red: Option<&str>) -> Result<Option<Node>, UiError> {
   let kind = text_of(value, "type").unwrap_or_default();
   let thumbnail = value.get("thumbnail");
   if matches!(kind.as_str(), "image" | "gifv") {
      let found = value
         .get("image")
         .filter(|_| kind == "image")
         .or(thumbnail);
      return Ok(found.and_then(|found| picture(&found, PICTURE, false, None)));
   }
   let words = put(BoxStyle {
      gap: 8,
      fill: true,
      ..COLUMN_BOX
   })?;
   let mut any = false;
   let mut add = |node: Node| {
      words.insert(&node, None);
      any = true;
   };
   let named = |key: &str| text_of(&value.get(key)?, "name");
   if let Some(provider) = named("provider") {
      add(label(&provider, 12, 400, red)?);
   }
   if let Some(author) = named("author") {
      add(label(&author, 14, 600, red)?);
   }
   if let Some(title) = text_of(value, "title") {
      let linked = text_of(value, "url").map(|_| "text-link");
      add(label(&title, 16, 600, red.or(linked))?);
   }
   if let Some(description) = text_of(value, "description") {
      add(match red {
         Some(_) => text(&description, red)?,
         None => Node::create_markup(Hook::LogsStatic.into(), &description)?,
      });
   }
   for field in value
      .get("fields")
      .map(|fields| fields.items())
      .unwrap_or_default()
   {
      let block = put(BoxStyle {
         gap: 2,
         ..COLUMN_BOX
      })?;
      block.insert(
         &label(&text_of(&field, "name").unwrap_or_default(), 14, 600, red)?,
         None,
      );
      if let Some(text) = text_of(&field, "value") {
         block.insert(&Node::create_markup(Hook::LogsStatic.into(), &text)?, None);
      }
      add(block);
   }
   let wide = kind == "article" || kind == "video";
   let large = value.get("image").or_else(|| {
      let wide = wide || value.get("video").is_some();
      value.get("thumbnail").filter(|_| wide)
   });
   if let Some(node) = large
      .as_ref()
      .and_then(|found| picture(found, EMBED_PICTURE, false, None))
   {
      add(node);
   }
   if let Some(footer) = value
      .get("footer")
      .and_then(|footer| text_of(&footer, "text"))
   {
      add(label(&footer, 12, 400, red)?);
   }
   if !any {
      return Ok(None);
   }
   let color = value.get("color").and_then(|color| color.unsigned());
   let card = put(BoxStyle {
      gap: 12,
      align: Align::Stretch,
      max_width: Some(520),
      background: Some("background-secondary".to_owned()),
      radius: 4,
      ..ROW_BOX
   })?;
   card.insert(
      &put(BoxStyle {
         width: Some(4),
         min_width: Some(4),
         background: Some(color.map_or_else(
            || "background-tertiary".to_owned(),
            |color| format!("#{:06x}", color & 0xFF_FFFF),
         )),
         ..COLUMN_BOX
      })?,
      None,
   );
   let padded = put(BoxStyle {
      fill: true,
      padding: (0, 12),
      gap: 16,
      ..ROW_BOX
   })?;
   padded.insert(&words, None);
   if large.is_none()
      && let Some(small) = thumbnail.and_then(|found| picture(&found, (80.0, 80.0), false, None))
   {
      padded.insert(&small, None);
   }
   card.insert(&padded, None);
   Ok(Some(card))
}

/// `text` with Discord's small "(edited)" after it.
fn edited(value: &str, red: Option<&str>, opacity: f32) -> Result<Node, UiError> {
   let line = put(BoxStyle {
      opacity,
      ..COLUMN_BOX
   })?;
   let drawn = if value.trim().is_empty() {
      small("(edited)", 10, 400, red)?
   } else {
      Node::create_message_text(Hook::LogsStatic.into(), value, red, Some("(edited)"))?
   };
   line.insert(&drawn, None);
   Ok(line)
}

/// A log ready to draw.
pub struct Shown<'log> {
   pub id:      u64,
   pub entry:   &'log Entry,
   pub message: Option<&'log Value>,
   pub author:  &'log Author,
   /// Draws who sent it and when, which a message right after another by the
   /// same person doesn't.
   pub starts:  bool,
   /// Links to the copies kept of attachments, by the attachment.
   pub copies:  &'log HashMap<u64, String>,
   /// Whether its spoilers were opened.
   pub opened:  bool,
}

/// The rows of the original's right-click menu, in its order.
pub const ACTIONS: [&str; 8] = [
   "Jump To Message",
   "Open user profile",
   "Copy Content",
   "Copy User ID",
   "Copy Message ID",
   "Copy Channel ID",
   "Copy Server ID",
   "Delete Log",
];

/// The action after the menu's own that shows a log's spoilers.
pub const OPEN_SPOILERS: u32 = 8;

/// The menu's rows for `entry`: the action, its name and whether it is red.
pub fn actions(
   entry: &Entry,
   guild: Option<u64>,
) -> impl Iterator<Item = (u32, &'static str, bool)> {
   let (channel, author) = (entry.channel.is_some(), entry.author.is_some());
   (0u32..).zip(ACTIONS).filter_map(move |(at, name)| {
      let there = match at {
         0 | 5 => channel,
         1 | 3 => author,
         6 => guild.is_some(),
         _ => true,
      };
      there.then_some((at, name, at == 7))
   })
}

fn menu(row: Node, log: &Shown<'_>, index: u32, guild: Option<u64>) -> Result<Node, UiError> {
   let menu = Node::create_context_menu(Hook::LogsStatic.into())?;
   menu.insert(&row, None);
   for (at, name, danger) in actions(log.entry, guild) {
      let entry = Component::Button(Button {
         label:    name.to_owned(),
         icon:     None,
         style:    if danger {
            ButtonStyle::Danger
         } else {
            ButtonStyle::Ghost
         },
         active:   false,
         disabled: false,
      });
      menu.insert(
         &Node::create(Hook::LogsRow(index, at).into(), &entry)?,
         None,
      );
   }
   Ok(menu)
}

pub fn draw(
   log: &Shown<'_>,
   places: &Places,
   index: u32,
   style: DeleteStyle,
   show_from: bool,
) -> Result<Node, UiError> {
   let entry = log.entry;
   let deleted = entry.deleted_at.is_some();
   let red = (deleted && style == DeleteStyle::Text).then_some(DANGER);
   let guild = places.guild_of(entry);
   let whole = put(BoxStyle {
      fill: true,
      margin: (if log.starts { 17 } else { 0 }, 0),
      ..COLUMN_BOX
   })?;
   let row = put(BoxStyle {
      gap: 16,
      fill: true,
      padding: (16, 2),
      background: (deleted && style == DeleteStyle::Overlay).then(|| OVERLAY.to_owned()),
      ..ROW_BOX
   })?;
   let side = put(BoxStyle {
      width: Some(40),
      min_width: Some(40),
      ..COLUMN_BOX
   })?;
   let body = put(BoxStyle {
      fill: true,
      ..COLUMN_BOX
   })?;
   if log.starts {
      let id = entry.author.unwrap_or(0);
      if let Ok(avatar) = Node::create_avatar(Hook::LogsStatic.into(), &log.author.picture(id), 40)
      {
         side.insert(&avatar, None);
      }
      let member = guild.and_then(|guild| places.members.get(&(guild, id)));
      let name = member
         .and_then(|member| member.nick.clone())
         .or_else(|| log.author.name().map(str::to_owned))
         .unwrap_or_else(|| {
            entry
               .author
               .map_or_else(|| "Unknown User".to_owned(), |id| id.to_string())
         });
      let color = member.and_then(|member| member.color.as_deref());
      let head = put(BoxStyle {
         gap: 8,
         align: Align::End,
         ..ROW_BOX
      })?;
      head.insert(
         &label(&name, 16, 500, Some(color.unwrap_or("text-strong")))?,
         None,
      );
      head.insert(&small(&time(sent(log.id)), 12, 500, red)?, None);
      body.insert(&head, None);
   }
   let edits: Vec<&Change> = entry
      .changes
      .iter()
      .filter(|change| !change.removed)
      .collect();
   for change in &edits {
      body.insert(&edited(&change.text, red, 0.8)?, None);
   }
   let marked = log
      .message
      .and_then(|message| text_of(message, "edited_timestamp"))
      .is_some();
   if marked || !edits.is_empty() {
      body.insert(&edited(&entry.content, red, 1.0)?, None);
   } else if !entry.content.trim().is_empty() {
      body.insert(&text(&entry.content, red)?, None);
   }
   let mut extras = attachments(log, red, index);
   let list = |key: &str| {
      log.message
         .and_then(|message| message.get(key))
         .map(|list| list.items())
         .unwrap_or_default()
   };
   for value in list("embeds") {
      extras.extend(embed(&value, red)?);
   }
   for sticker in list("sticker_items") {
      let Some(id) = sticker.get("id").and_then(|id| id.unsigned()) else {
         continue;
      };
      // Lottie stickers are drawings, with no picture to fetch.
      let drawing = sticker.get("format_type").and_then(|kind| kind.unsigned()) == Some(3);
      let node = if drawing {
         label(&text_of(&sticker, "name").unwrap_or_default(), 16, 400, red)?
      } else {
         Node::create(
            Hook::LogsStatic.into(),
            &Component::Image(Image {
               url:    format!("https://media.discordapp.net/stickers/{id}.webp?size=160"),
               width:  160,
               height: 160,
            }),
         )?
      };
      extras.push(node);
   }
   for change in entry.changes.iter().filter(|change| change.removed) {
      extras.push(file(&change.text, None, Some(DANGER))?);
   }
   if !extras.is_empty() {
      let below = put(BoxStyle {
         gap: 4,
         align: Align::Start,
         padding: (0, 2),
         ..COLUMN_BOX
      })?;
      for extra in &extras {
         below.insert(extra, None);
      }
      body.insert(&below, None);
   }
   row.insert(&side, None);
   row.insert(&body, None);
   whole.insert(&row, None);
   if show_from && let Some(from) = places.from(entry, log.author.username.as_deref()) {
      let line = put(BoxStyle {
         padding: (12, 0),
         ..ROW_BOX
      })?;
      // The original's red for deleted ones names a class its styles don't
      // have.
      let color = if deleted { "text-default" } else { "white-600" };
      line.insert(&label(&from, 14, 400, Some(color))?, None);
      whole.insert(&line, None);
   }
   menu(whole, log, index, guild)
}
