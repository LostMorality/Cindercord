//! The names of the people around, which are never taken for typos.

use std::collections::HashSet;

use crate::sunbird::plugin::{
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   types::Place,
};

const MOST: usize = 20_000;

const MEMBERS: &str = "SELECT coalesce(json_extract(CAST(m.v AS TEXT), '$.nick'), \
                       json_extract(CAST(u.v AS TEXT), '$.global_name')) FROM members m LEFT JOIN users u \
                       ON u.k = substr(m.k, -20) WHERE m.k LIKE ?";
const RECIPIENTS: &str = "SELECT json_extract(CAST(u.v AS TEXT), '$.global_name') FROM channels c, \
                          json_each(CAST(c.v AS TEXT), '$.recipient_ids') r JOIN users u ON u.k = \
                          substr('00000000000000000000' || r.value, -20) WHERE c.k LIKE ?";
const FRIENDS: &str = "SELECT json_extract(CAST(u.v AS TEXT), '$.global_name') FROM relationships r JOIN users u \
                       ON u.k = substr(r.k, -20) WHERE json_extract(CAST(r.v AS TEXT), '$.type') = 1";

async fn add(names: &mut HashSet<String>, query: &str, args: Vec<String>) {
   let found = match sql(query.to_owned(), args).await {
      Ok(found) => found,
      Err(err) => {
         write(Level::Info, &format!("names not read: {err}"));
         return;
      },
   };
   for row in &found.rows {
      let Some(Cell::Text(name)) = row.first() else {
         continue;
      };
      if names.len() > MOST {
         return;
      }
      names.extend(
         name
            .split(|c: char| !(c.is_alphabetic() || matches!(c, '\'' | '\u{2019}')))
            .filter(|part| part.chars().count() > 2 && part.starts_with(char::is_uppercase))
            .map(crate::engine::normalize),
      );
   }
}

/// The name parts, lowercase, of the open server's members or the direct
/// message's people, and of the user's friends.
pub async fn around(place: Place) -> HashSet<String> {
   let mut names = HashSet::new();
   if let Some(guild) = place.guild {
      add(&mut names, MEMBERS, vec![format!("{guild:020}:%")]).await;
   } else if let Some(channel) = place.channel {
      add(&mut names, RECIPIENTS, vec![format!("%{channel:020}")]).await;
   }
   add(&mut names, FRIENDS, Vec::new()).await;
   names
}
