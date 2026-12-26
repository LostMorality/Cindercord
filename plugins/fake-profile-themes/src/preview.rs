//! The profile card on the settings page, in the colors of the two pickers.

use std::cell::RefCell;

use super::sunbird::plugin::{
   host::current_user,
   json::Value,
   stores::{
      Cell,
      sql,
   },
   ui::{
      Align,
      BoxStyle,
      Justify,
      Label,
      Mounted,
      Node,
      UiError,
      mount,
   },
};

const INERT: u32 = 0;
const WIDTH: u32 = 340;
/// The dark layer Discord lays over a profile's colors, so its text reads.
const SHADE: &str = "#00000099";
const WHITE: &str = "#ffffff";

const PLAIN: BoxStyle = BoxStyle {
   row:          false,
   gap:          0,
   align:        Align::Stretch,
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

struct Card {
   _mounted: Mounted,
   /// The whole card, which has both colors, and its banner, which has one.
   card:     Node,
   banner:   Node,
   /// What is drawn of the user, once they are known.
   user:     Node,
   parts:    Vec<Node>,
   shown:    Option<u64>,
}

thread_local! {
   static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
}

fn card(primary: u32, accent: u32) -> BoxStyle {
   BoxStyle {
      width: Some(WIDTH),
      padding: (4, 4),
      margin: (0, 8),
      background: Some(format!("#{primary:06x} #{accent:06x}")),
      radius: 8,
      ..PLAIN
   }
}

fn banner(primary: u32) -> BoxStyle {
   BoxStyle {
      height: Some(105),
      background: Some(format!("#{primary:06x}")),
      radius: 6,
      ..PLAIN
   }
}

/// Puts the card on the settings page in place of the notice `key`, where the
/// client takes nodes there.
pub fn embed(key: &str, primary: u32, accent: u32) -> Result<(), UiError> {
   let root = Node::create_box(INERT, &card(primary, accent))?;
   let body = Node::create_box(INERT, &BoxStyle {
      background: Some(SHADE.to_owned()),
      radius: 6,
      ..PLAIN
   })?;
   let top = Node::create_box(INERT, &banner(primary))?;
   let user = Node::create_box(INERT, &BoxStyle {
      gap: 4,
      padding: (16, 16),
      ..PLAIN
   })?;
   body.insert(&top, None);
   body.insert(&user, None);
   root.insert(&body, None);
   let mounted = mount(&format!("settings-page:{key}"), &root)?;
   CARD.set(Some(Card {
      _mounted: mounted,
      card: root,
      banner: top,
      user,
      parts: Vec::new(),
      shown: None,
   }));
   Ok(())
}

/// Draws the card in new colors.
pub fn recolor(primary: u32, accent: u32) {
   CARD.with_borrow(|shown| {
      if let Some(shown) = shown {
         let _ = shown.card.update_box(&card(primary, accent));
         let _ = shown.banner.update_box(&banner(primary));
      }
   });
}

struct Person {
   name:     String,
   username: String,
   picture:  String,
}

fn person(id: u64, user: &Value) -> Option<Person> {
   let text = |key: &str| user.get(key)?.text().filter(|text| !text.is_empty());
   let username = text("username")?;
   Some(Person {
      name: text("global_name").unwrap_or_else(|| username.clone()),
      username,
      picture: text("avatar").map_or_else(
         || {
            format!(
               "https://cdn.discordapp.com/embed/avatars/{}.png",
               (id >> 22) % 6
            )
         },
         |hash| format!("https://cdn.discordapp.com/avatars/{id}/{hash}.webp?size=128"),
      ),
   })
}

fn show(card: &mut Card, person: &Person) -> Result<(), UiError> {
   let line = |text: &str, size: u32, weight: u32| {
      Node::create_label(INERT, &Label {
         text: text.to_owned(),
         size,
         weight,
         color: Some(WHITE.to_owned()),
         opacity: 1.0,
         clip: true,
      })
   };
   let parts = [
      Node::create_avatar(INERT, &person.picture, 80)?,
      line(&person.name, 20, 700)?,
      line(&person.username, 14, 400)?,
   ];
   for part in card.parts.drain(..) {
      card.user.remove(&part);
   }
   for part in &parts {
      card.user.insert(part, None);
   }
   card.parts.extend(parts);
   Ok(())
}

/// Draws the signed-in user on the card, when Discord has them written down.
/// Whether nothing is left to draw.
pub async fn introduce() -> bool {
   if CARD.with_borrow(Option::is_none) {
      return true;
   }
   let Some(me) = current_user() else {
      return false;
   };
   if CARD.with_borrow(|card| card.as_ref().is_none_or(|card| card.shown == Some(me))) {
      return true;
   }
   // The account's own row has no more than its name where the users have it.
   let query = "SELECT CAST(v AS TEXT) FROM (SELECT v, 0 AS place FROM users WHERE k = ? UNION ALL \
                SELECT v, 1 FROM meta WHERE k = 'me') ORDER BY place LIMIT 1";
   let found = sql(query.to_owned(), vec![format!("{me:020}")]).await;
   let Some(Cell::Text(text)) = found
      .ok()
      .and_then(|found| found.rows.into_iter().next()?.into_iter().next())
   else {
      return false;
   };
   let Some(person) = Value::parse(&text)
      .filter(|user| user.get("id").and_then(|id| id.unsigned()) == Some(me))
      .and_then(|user| person(me, &user))
   else {
      return false;
   };
   CARD.with_borrow_mut(|card| {
      if let Some(card) = card
         && card.shown != Some(me)
         && show(card, &person).is_ok()
      {
         card.shown = Some(me);
      }
   });
   true
}
