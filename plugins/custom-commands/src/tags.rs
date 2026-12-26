//! The saved tags and the arguments in their messages.

use crate::{
   FromJson,
   ToJson,
   sunbird::plugin::storage,
};

const STORED: &str = "tagsList";
/// How much of each message `/tags list` shows, in UTF-16 units.
const LISTED: usize = 72;

#[derive(Clone, Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
pub struct Entry {
   pub name:    String,
   pub message: String,
}

/// Every tag, oldest first.
#[derive(Clone, Default)]
pub struct Tags(Vec<Entry>);

impl Tags {
   pub fn load() -> Result<Self, String> {
      storage::get(STORED).map_or_else(
         || Ok(Self::default()),
         |saved| {
            <Vec<Entry> as FromJson>::parse(&saved)
               .map(Self)
               .ok_or_else(|| "the saved tags can't be read, so they were left alone".to_owned())
         },
      )
   }

   pub fn save(&self) -> bool {
      storage::set(STORED, &self.0.to_json()).is_ok()
   }

   pub fn all(&self) -> &[Entry] {
      &self.0
   }

   pub fn get(&self, name: &str) -> Option<&Entry> {
      self.0.iter().find(|tag| tag.name == name)
   }

   /// Adds `tag` at the end, or in the place of the one with its name.
   pub fn add(&mut self, tag: Entry) {
      match self.0.iter_mut().find(|held| held.name == tag.name) {
         Some(held) => *held = tag,
         None => self.0.push(tag),
      }
   }

   pub fn remove(&mut self, name: &str) {
      self.0.retain(|tag| tag.name != name);
   }

   pub fn list(&self) -> String {
      self
         .0
         .iter()
         .map(|tag| format!("`{}`: {}", tag.name, start(&tag.message)))
         .collect::<Vec<_>>()
         .join("\n")
   }
}

fn start(message: &str) -> String {
   let mut units = 0;
   let cut = message.char_indices().find(|(_, letter)| {
      units += letter.len_utf16();
      units > LISTED
   });
   let shown = cut.map_or(message, |(at, _)| &message[..at]);
   let more = if cut.is_some() { "..." } else { "" };
   format!("{}{more}", shown.replace("\\n", " "))
}

#[derive(Clone)]
pub struct TagArgument {
   pub name:    String,
   pub default: Option<String>,
}

/// The next `{{...}}` in `text`: where it starts, what it holds and where it
/// ends. It holds at least one character and no line break.
fn variable(text: &str) -> Option<(usize, &str, usize)> {
   let mut from = 0;
   loop {
      let open = from + text[from..].find("{{")?;
      let inside = &text[open + 2..];
      let first = inside.chars().next()?.len_utf8();
      let line = inside
         .find(['\n', '\r', '\u{2028}', '\u{2029}'])
         .unwrap_or(inside.len());
      if let Some(close) = inside.get(first..line).and_then(|rest| rest.find("}}")) {
         let end = first + close;
         return Some((open, &inside[..end], open + 2 + end + 2));
      }
      from = open + 1;
   }
}

/// A variable's name and its default, like `mood = great`.
fn halves(value: &str) -> (&str, Option<&str>) {
   let mut parts = value.split('=').map(str::trim);
   (parts.next().unwrap_or_default(), parts.next())
}

/// What `message` asks for, each name once.
pub fn arguments(message: &str) -> Vec<TagArgument> {
   let mut found = Vec::<TagArgument>::new();
   let mut rest = message;
   while let Some((_, value, end)) = variable(rest) {
      let (name, default) = halves(value);
      let name = name.to_lowercase();
      if !name.is_empty() && found.iter().all(|argument| argument.name != name) {
         found.push(TagArgument {
            name,
            default: default.map(str::to_owned),
         });
      }
      rest = &rest[end..];
   }
   found
}

/// `message` with every variable as `given` has it, else its default, else as
/// it is written.
pub fn filled(message: &str, given: impl Fn(&str) -> Option<String>) -> String {
   let mut out = String::with_capacity(message.len());
   let mut rest = message;
   while let Some((at, value, end)) = variable(rest) {
      out.push_str(&rest[..at]);
      let (name, default) = halves(value);
      match given(name).or_else(|| default.map(str::to_owned)) {
         Some(text) => out.push_str(&text),
         None => out.push_str(&rest[at..end]),
      }
      rest = &rest[end..];
   }
   out.push_str(rest);
   out.replace("\\n", "\n")
}
