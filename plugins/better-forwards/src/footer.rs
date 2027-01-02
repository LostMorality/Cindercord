//! The line under a forwarded message: the server and channel it is from, and
//! when it was sent.

use std::{
   cell::RefCell,
   collections::VecDeque,
};

use sunbird_sdk::{
   BoxPlace,
   BoxSide,
};

use crate::{
   Hook,
   look::{
      PLAIN,
      icon,
      label,
      put,
      row,
   },
   lookup::{
      self,
      Guild,
      acronym,
      words,
   },
   sunbird::plugin::{
      entities::Message,
      host::{
         local_offset,
         now,
      },
      stores::find_message,
      types::Icon,
      ui::{
         Align,
         BoxHover,
         BoxStyle,
         Component,
         Dialog,
         DialogSize,
         Image,
         Justify,
         MarkupLook,
         Mounted,
         Node,
         UiError,
         mount_in_box,
         open_narrow_dialog,
         open_url,
         set_hover_color,
      },
   },
};

const MUTED: &str = "text-muted";
const HOVERED: &str = "interactive-text-hover";
const FONT: u32 = 14;
/// Equicord's arrow, 12 pixels of it at the left of 16.
const ARROW: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -4 32 32"><path d="M9.3 5.3a1 1 0 0 0 0 1.4l5.29 5.3-5.3 5.3a1 1 0 1 0 1.42 1.4l6-6a1 1 0 0 0 0-1.4l-6-6a1 1 0 0 0-1.42 0Z"/></svg>"#;
/// Footers kept, more than the client remembers it told of.
const MOST: usize = 400;

struct Footer {
   message:  u64,
   from:     From,
   _mounted: Mounted,
}

/// What a message was forwarded from.
#[derive(Clone, Copy, PartialEq, Eq)]
struct From {
   guild:   Option<u64>,
   channel: u64,
   message: u64,
}

thread_local! {
   static FOOTERS: RefCell<VecDeque<Footer>> = RefCell::default();
   static CARD: RefCell<Option<Mounted>> = const { RefCell::new(None) };
}

fn source(message: &Message) -> Option<From> {
   let reference = message.json().get("message_reference")?;
   let id = |key: &str| reference.get(key).and_then(|id| id.unsigned());
   (reference.get("type").and_then(|kind| kind.integer()) == Some(1)).then_some(From {
      guild:   id("guild_id"),
      channel: id("channel_id")?,
      message: id("message_id")?,
   })
}

/// Year, month, day and seconds of the day at `ms` where the device is.
fn civil(ms: u64) -> (i64, i64, i64, i64) {
   let seconds =
      i64::try_from(ms / 1000).unwrap_or(0) + i64::from(local_offset(ms).unwrap_or(0));
   let (days, of_day) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
   let shifted = days + 719_468;
   let era = shifted.div_euclid(146_097);
   let doe = shifted.rem_euclid(146_097);
   let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let month = if mp < 10 { mp + 3 } else { mp - 9 };
   (
      yoe + era * 400 + i64::from(month <= 2),
      month,
      doy - (153 * mp + 2) / 5 + 1,
      of_day,
   )
}

/// When the message `id` was sent, as Discord writes a message's time.
fn sent(id: u64) -> String {
   const EPOCH: u64 = 1_420_070_400_000;
   const DAY: u64 = 86_400_000;
   let ms = (id >> 22) + EPOCH;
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
      .saturating_add(DAY / 2);
   if on(today) == (year, month, day) {
      clock
   } else if on(noon.saturating_sub(DAY)) == (year, month, day) {
      format!("Yesterday at {clock}")
   } else {
      format!("{month}/{day}/{:02}, {clock}", year.rem_euclid(100))
   }
}

/// One part of the line, with what it opens on a press.
fn element(tag: Option<Hook>, picture: Option<Node>, text: &Node) -> Result<Node, UiError> {
   let node = put(tag.unwrap_or(Hook::Still), &BoxStyle {
      padding: (0, 1),
      radius: 4,
      hover: tag.map(|_| {
         BoxHover {
            background: Some("interactive-background-hover".to_owned()),
            border:     None,
            opacity:    1.0,
         }
      }),
      pressable: tag.is_some(),
      ..row(2)
   })?;
   // The gap after it is the room at the left.
   node.insert(&put(Hook::Still, &PLAIN)?, None);
   if let Some(picture) = &picture {
      node.insert(picture, None);
   }
   node.insert(text, None);
   if tag.is_some() {
      node.insert(&icon(Icon::Svg(ARROW.to_owned()), MUTED)?, None);
      let _ = set_hover_color(&node, Some(HOVERED));
   }
   Ok(node)
}

fn written(text: &str) -> Result<Node, UiError> {
   label(text, FONT, 400, MUTED)
}

/// `node` with the 2 pixels more after it a picture has.
fn spaced(node: &Node) -> Result<Node, UiError> {
   let held = put(Hook::Still, &row(2))?;
   held.insert(node, None);
   held.insert(&put(Hook::Still, &PLAIN)?, None);
   Ok(held)
}

fn icon_url(id: u64, hash: &str, size: u32) -> String {
   format!("https://cdn.discordapp.com/icons/{id}/{hash}.webp?size={size}")
}

fn server_icon(id: u64, guild: &Guild) -> Result<Node, UiError> {
   if guild.known
      && let Ok(node) = Node::create_server_icon(Hook::Still.into(), id, 16)
   {
      return spaced(&node);
   }
   let node = if let Some(hash) = &guild.icon {
      Node::create(
         Hook::Still.into(),
         &Component::Image(Image {
            url:    icon_url(id, hash, 32),
            width:  16,
            height: 16,
         }),
      )?
   } else {
      let node = put(Hook::Still, &BoxStyle {
         width: Some(16),
         height: Some(16),
         radius: 4,
         background: Some("background-base-lower".to_owned()),
         justify: Justify::Center,
         ..row(0)
      })?;
      node.insert(&label(&acronym(&guild.name), 10, 400, "text-default")?, None);
      node
   };
   spaced(&node)
}

async fn drawn(from: From, here: Option<u64>) -> Result<Node, UiError> {
   let line = put(Hook::Still, &row(0))?;
   if let Some(id) = from.guild.filter(|guild| here != Some(*guild)) {
      let guild = lookup::guild(id).await;
      let picture = guild
         .as_ref()
         .map(|guild| server_icon(id, guild))
         .transpose()?;
      let name = guild.map_or_else(|| "View server".to_owned(), |guild| guild.name);
      line.insert(
         &element(Some(Hook::Server(from.message)), picture, &written(&name)?)?,
         None,
      );
   }
   let tag = Some(Hook::Channel(from.message));
   let part = match lookup::channel(from.guild, from.channel).await {
      Some(channel) => {
         let picture = match &channel.picture {
            Some(url) => spaced(&Node::create_avatar(Hook::Still.into(), url, 16)?)?,
            None => icon(Icon::Mana(channel.glyph.to_owned()), MUTED)?,
         };
         element(tag, Some(picture), &written(&channel.name)?)?
      },
      None => {
         let (glyph, name) = if from.guild.is_some() {
            ("Text", "unknown channel")
         } else {
            ("At", "Unknown User")
         };
         let name = Node::create_markup(Hook::Still.into(), &format!("*{name}*"))?;
         name.set_markup_look(&MarkupLook {
            centered: false,
            color:    Some(MUTED.to_owned()),
            size:     Some(FONT),
            weight:   Some(400),
         })?;
         element(
            tag,
            Some(icon(Icon::Mana(glyph.to_owned()), MUTED)?),
            &name,
         )?
      },
   };
   line.insert(&part, None);
   line.insert(&element(None, None, &written(&sent(from.message))?)?, None);
   Ok(line)
}

/// Draws the line under `message` where Discord has its own.
pub async fn show(message: u64) {
   let known = FOOTERS.with_borrow(|footers| {
      footers
         .iter()
         .find(|footer| footer.message == message)
         .map(|footer| footer.from)
   });
   let Some(found) = find_message(message).await else {
      return;
   };
   let Some(from) = source(&found) else {
      return;
   };
   if known == Some(from) {
      return;
   }
   let here = match found.guild() {
      Some(guild) => Some(guild),
      None => {
         match found.channel() {
            Some(channel) => lookup::guild_of(channel).await,
            None => None,
         }
      },
   };
   let place = BoxPlace {
      on: "forward-footer",
      ids: &[message],
      side: BoxSide::Replace,
      margin: [3.0, -2.0],
      ..BoxPlace::default()
   };
   let Ok(root) = drawn(from, here).await else {
      return;
   };
   let Ok(mounted) = mount_in_box(&place.json(), &root) else {
      return;
   };
   FOOTERS.with_borrow_mut(|footers| {
      footers.retain(|footer| footer.message != message);
      footers.push_back(Footer {
         message,
         from,
         _mounted: mounted,
      });
      if footers.len() > MOST {
         footers.pop_front();
      }
   });
}

fn from(original: u64) -> Option<From> {
   FOOTERS.with_borrow(|footers| {
      footers
         .iter()
         .map(|footer| footer.from)
         .find(|from| from.message == original)
   })
}

/// Goes to the forwarded message `original`.
pub fn jump(original: u64) {
   if let Some(from) = from(original) {
      let guild = from
         .guild
         .map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
      let _ = open_url(&format!(
         "discord://-/channels/{guild}/{}/{original}",
         from.channel
      ));
   }
}

fn count(number: Option<u64>) -> Option<String> {
   let digits = number?.to_string();
   let mut out = String::new();
   for (at, digit) in digits.chars().enumerate() {
      if at > 0 && (digits.len() - at) % 3 == 0 {
         out.push(',');
      }
      out.push(digit);
   }
   Some(out)
}

/// Shows the card of the server `original` was forwarded from.
pub async fn server_card(original: u64) {
   let Some(id) = from(original).and_then(|from| from.guild) else {
      return;
   };
   let profile = lookup::asked(format!("/guilds/{id}/profile")).await;
   let held = lookup::guild(id).await;
   // As the original asks for it, where the server has its widget on.
   let widget = if profile.is_none() && held.is_none() {
      lookup::asked(format!("/guilds/{id}/widget.json")).await
   } else {
      None
   };
   let about = profile.as_ref().or(widget.as_ref());
   let Some(name) = about
      .and_then(|about| words(about, "name"))
      .or_else(|| held.as_ref().map(|guild| guild.name.clone()))
   else {
      return;
   };
   let hash = profile
      .as_ref()
      .and_then(|profile| words(profile, "icon_hash"))
      .or_else(|| held.as_ref().and_then(|guild| guild.icon.clone()));
   if held.is_none() {
      lookup::learned(id, Guild {
         name:  name.clone(),
         icon:  hash.clone(),
         known: false,
      });
   }
   let number = |key: &str| about?.get(key)?.unsigned();
   let card = card(
      id,
      &name,
      hash.as_deref(),
      count(number("online_count").or_else(|| number("presence_count"))),
      count(number("member_count")),
      profile
         .as_ref()
         .and_then(|profile| words(profile, "description")),
   );
   let mounted = card.and_then(|root| {
      open_narrow_dialog(
         &Dialog {
            title:    name.clone(),
            subtitle: None,
            size:     DialogSize::Small,
         },
         &root,
         None,
      )
   });
   if let Ok(mounted) = mounted {
      CARD.set(Some(mounted));
   }
}

pub fn close_card() {
   CARD.set(None);
}

fn card(
   id: u64,
   name: &str,
   hash: Option<&str>,
   online: Option<String>,
   members: Option<String>,
   description: Option<String>,
) -> Result<Node, UiError> {
   let root = put(Hook::Card, &BoxStyle {
      fill: true,
      gap: 12,
      ..PLAIN
   })?;
   let head = put(Hook::Still, &row(12))?;
   if let Some(hash) = hash {
      let picture = Component::Image(Image {
         url:    icon_url(id, hash, 128),
         width:  64,
         height: 64,
      });
      head.insert(&Node::create(Hook::Still.into(), &picture)?, None);
   }
   let words = put(Hook::Still, &BoxStyle {
      gap: 4,
      align: Align::Start,
      ..PLAIN
   })?;
   words.insert(&label(name, 20, 600, "text-strong")?, None);
   let counts = [
      online.map(|online| format!("{online} Online")),
      members.map(|members| format!("{members} Members")),
   ];
   let counts = counts.into_iter().flatten().collect::<Vec<_>>().join("  \u{2022}  ");
   if !counts.is_empty() {
      words.insert(&label(&counts, FONT, 400, "text-subtle")?, None);
   }
   head.insert(&words, None);
   root.insert(&head, None);
   if let Some(description) = description {
      root.insert(&label(&description, FONT, 400, "text-default")?, None);
   }
   Ok(root)
}

