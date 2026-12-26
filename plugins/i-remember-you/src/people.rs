//! Who is remembered, by server, in the shape the original saves.

use std::collections::HashMap;

use crate::sunbird::plugin::json::Value;

/// The group of people met outside servers.
pub const DM: &str = "dm";

pub fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

pub fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text()
}

pub struct Person {
   pub id:       u64,
   pub username: String,
   pub tag:      String,
   pub icon:     Option<String>,
   pub owner:    bool,
   pub updated:  Option<u64>,
}

impl Person {
   /// A Discord user object met at `now`, none for a bot.
   pub fn met(user: &Value, now: u64) -> Option<Self> {
      if user.get("bot").and_then(|bot| bot.boolean()) == Some(true) {
         return None;
      }
      let id = unsigned(user, "id")?;
      let username = text(user, "username")?;
      let discriminator = text(user, "discriminator").filter(|number| number != "0");
      let tag = discriminator
         .as_ref()
         .map_or_else(|| username.clone(), |number| format!("{username}#{number}"));
      let icon = text(user, "avatar").map_or_else(
         || {
            let pick = discriminator
               .and_then(|number| number.parse::<u64>().ok())
               .map_or((id >> 22) % 6, |number| number % 5);
            format!("https://cdn.discordapp.com/embed/avatars/{pick}.png")
         },
         |hash| format!("https://cdn.discordapp.com/avatars/{id}/{hash}.webp?size=128"),
      );
      Some(Self {
         id,
         username,
         tag,
         icon: Some(icon),
         owner: false,
         updated: Some(now),
      })
   }

   fn read(value: &Value) -> Option<Self> {
      let extra = value.get("extra");
      let extra = extra.as_ref();
      let username = text(value, "username")?;
      Some(Self {
         id: unsigned(value, "id")?,
         tag: text(value, "tag").unwrap_or_else(|| username.clone()),
         username,
         icon: text(value, "iconURL"),
         owner: extra.and_then(|extra| extra.get("isOwner")?.boolean()) == Some(true),
         updated: extra.and_then(|extra| unsigned(extra, "updatedAt")),
      })
   }

   fn write(&self, out: &mut String) {
      out.push_str(&format!(
         r#""{0}":{{"id":"{0}","username":{1},"tag":{2},"extra":{{"#,
         self.id,
         quote(&self.username),
         quote(&self.tag)
      ));
      if self.owner {
         out.push_str(r#""isOwner":true"#);
      }
      if let Some(at) = self.updated {
         if self.owner {
            out.push(',');
         }
         out.push_str(&format!(r#""updatedAt":{at}"#));
      }
      out.push('}');
      if let Some(icon) = &self.icon {
         out.push_str(&format!(r#","iconURL":{}"#, quote(icon)));
      }
      out.push('}');
   }
}

pub struct Group {
   /// The server's id, or [`DM`].
   pub key:  String,
   pub name: String,
   pub list: Vec<Person>,
   /// Where each person is in `list`.
   at:       HashMap<u64, usize>,
}

impl Group {
   fn new(key: String, name: String) -> Self {
      Self {
         key,
         name,
         list: Vec::new(),
         at: HashMap::new(),
      }
   }

   fn put(&mut self, mut person: Person) {
      if let Some(&at) = self.at.get(&person.id) {
         let known = &mut self.list[at];
         person.owner |= known.owner;
         person.updated = person.updated.or(known.updated);
         *known = person;
      } else {
         self.at.insert(person.id, self.list.len());
         self.list.push(person);
      }
   }
}

/// Everyone remembered, each group in the order it was first met.
#[derive(Default)]
pub struct Collection(pub Vec<Group>);

impl Collection {
   pub fn read(json: &str) -> Self {
      let mut groups = Vec::new();
      for (key, value) in Value::parse(json)
         .map(|all| all.entries())
         .unwrap_or_default()
      {
         let name = text(&value, "name").unwrap_or_else(|| key.clone());
         let mut group = Group::new(key, name);
         for (_, person) in value
            .get("users")
            .map(|users| users.entries())
            .unwrap_or_default()
         {
            if let Some(person) = Person::read(&person) {
               group.put(person);
            }
         }
         groups.push(group);
      }
      Self(groups)
   }

   pub fn write(&self) -> String {
      let mut out = "{".to_owned();
      for (index, group) in self.0.iter().enumerate() {
         if index > 0 {
            out.push(',');
         }
         let key = quote(&group.key);
         out.push_str(&format!(
            r#"{key}:{{"name":{},"id":{key},"users":{{"#,
            quote(&group.name)
         ));
         for (index, person) in group.list.iter().enumerate() {
            if index > 0 {
               out.push(',');
            }
            person.write(&mut out);
         }
         out.push_str("}}");
      }
      out.push('}');
      out
   }

   /// Puts `person` in the group of `server`, by id and name.
   pub fn remember(&mut self, server: Option<&(u64, String)>, person: Person) {
      let key = server.map_or_else(|| DM.to_owned(), |(id, _)| id.to_string());
      let at = self
         .0
         .iter()
         .position(|group| group.key == key)
         .unwrap_or_else(|| {
            let name = server
               .map(|(_, name)| name.clone())
               .filter(|name| !name.is_empty())
               .unwrap_or_else(|| DM.to_owned());
            self.0.push(Group::new(key, name));
            self.0.len() - 1
         });
      self.0[at].put(person);
   }
}

fn quote(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for ch in text.chars() {
      match ch {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         ch if u32::from(ch) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(ch))),
         ch => out.push(ch),
      }
   }
   out.push('"');
   out
}
