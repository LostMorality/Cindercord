//! The rules, how they are kept, and what they do to a text.

use super::{
   ToJson as _,
   sunbird::plugin::{
      json::{
         Kind as JsonKind,
         Value,
      },
      log::{
         Level,
         write,
      },
      regex::{
         Pattern,
         PatternFlags,
      },
      storage,
   },
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
   Simple,
   Regex,
}

impl Kind {
   pub const ALL: [Self; 2] = [Self::Simple, Self::Regex];

   /// Where the rules are stored, and their name in an exported file.
   pub const fn key(self) -> &'static str {
      match self {
         Self::Simple => "stringRules",
         Self::Regex => "regexRules",
      }
   }
}

pub const MINE: &str = "myMessages";
pub const OTHERS: &str = "othersMessages";
pub const ALL: &str = "allMessages";

#[derive(Clone)]
pub struct Rule {
   /// Names the rule's card while the plugin runs. Not saved.
   pub id:           u32,
   pub name:         String,
   pub find:         String,
   pub replace:      String,
   pub includes:     String,
   pub not_includes: String,
   pub scope:        String,
}

impl Rule {
   fn empty(id: u32) -> Self {
      Self {
         id,
         name: String::new(),
         find: String::new(),
         replace: String::new(),
         includes: String::new(),
         not_includes: String::new(),
         scope: MINE.to_owned(),
      }
   }

   /// Whether nothing at all is filled in.
   fn blank(&self) -> bool {
      [
         &self.name,
         &self.find,
         &self.replace,
         &self.includes,
         &self.not_includes,
      ]
      .into_iter()
      .all(String::is_empty)
   }

   fn read(id: u32, value: &Value) -> Self {
      let field = |key: &str| {
         value
            .get(key)
            .and_then(|value| value.text())
            .unwrap_or_default()
      };
      let scope = field("scope");
      Self {
         id,
         name: field("name"),
         find: field("find"),
         replace: field("replace"),
         includes: field("onlyIfIncludes"),
         not_includes: field("onlyIfNotIncludes"),
         scope: if scope.is_empty() {
            MINE.to_owned()
         } else {
            scope
         },
      }
   }

   fn fields(&self) -> [(&'static str, &str); 6] {
      [
         ("name", &self.name),
         ("find", &self.find),
         ("replace", &self.replace),
         ("onlyIfIncludes", &self.includes),
         ("onlyIfNotIncludes", &self.not_includes),
         ("scope", &self.scope),
      ]
   }

   pub fn title(&self, index: usize) -> String {
      if !self.name.is_empty() {
         self.name.clone()
      } else if self.find.is_empty() {
         format!("Empty Rule {}", index + 1)
      } else {
         format!("Rule {} - {}", index + 1, self.find)
      }
   }

   pub fn matches(&self, query: &str) -> bool {
      if query.is_empty() {
         return true;
      }
      let query = query.trim().to_lowercase();
      [
         &self.name,
         &self.find,
         &self.replace,
         &self.includes,
         &self.not_includes,
      ]
      .into_iter()
      .any(|value| value.to_lowercase().contains(&query))
   }

   /// Whether the rule runs on a text of `scope`, by what it holds.
   fn runs_on(&self, text: &str, scope: &str) -> bool {
      !self.find.is_empty()
         && (self.includes.is_empty() || text.contains(&self.includes))
         && (self.not_includes.is_empty() || !text.contains(&self.not_includes))
         && (self.scope == ALL || self.scope == scope || scope == ALL)
   }
}

/// `text` as a regex as the original reads it: `/pattern/flags`, or a bare
/// pattern, which replaces every match.
pub fn regex(text: &str) -> Result<Pattern, String> {
   let body = text
      .strip_prefix('/')
      .filter(|body| !body.is_empty())
      .unwrap_or(text);
   let split = body.rsplit_once('/').filter(|(source, letters)| {
      !source.is_empty() && letters.chars().all(|letter| "gimsuyv".contains(letter))
   });
   let (source, letters) = split.unwrap_or((body, "g"));
   let mut flags = PatternFlags::empty();
   for letter in letters.chars() {
      flags |= match letter {
         'g' => PatternFlags::GLOBAL,
         'i' => PatternFlags::IGNORE_CASE,
         'm' => PatternFlags::MULTILINE,
         's' => PatternFlags::DOT_ALL,
         'u' | 'v' => PatternFlags::UNICODE,
         _ => return Err(format!("Invalid flags: '{letter}' isn't supported here")),
      };
   }
   Pattern::parse(source, flags)
      .map_err(|err| format!("Invalid regular expression: /{source}/: {err}"))
}

fn escape(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   for letter in text.chars() {
      if "\\^$.*+?()[]{}|/".contains(letter) {
         out.push('\\');
      }
      out.push(letter);
   }
   out
}

/// `text` without one space at either end.
fn unpadded(text: &str) -> &str {
   let text = text.strip_prefix(char::is_whitespace).unwrap_or(text);
   text.strip_suffix(char::is_whitespace).unwrap_or(text)
}

#[derive(Default)]
pub struct Rules {
   lists:    [Vec<Rule>; 2],
   /// The pattern of each rule, none for one that has none to run.
   patterns: [Vec<Option<Pattern>>; 2],
   given:    u32,
}

impl Rules {
   /// The stored rules, or those of the `find=>replace` lines `lines` that
   /// were kept before.
   pub fn load(lines: impl FnOnce() -> String) -> Self {
      let mut rules = Self::default();
      let stored = Kind::ALL.map(|kind| storage::get(kind.key()));
      if stored.iter().all(Option::is_none) {
         rules.take_lines(&lines());
      }
      for (kind, stored) in Kind::ALL.into_iter().zip(stored) {
         let kept = stored
            .as_deref()
            .and_then(Value::parse)
            .map(|list| list.items())
            .unwrap_or_default();
         for value in &kept {
            let rule = Rule::read(rules.next(), value);
            rules.lists[kind as usize].push(rule);
         }
         if rules.lists[kind as usize].is_empty() {
            rules.add(kind);
         }
         rules.compile(kind);
      }
      rules
   }

   fn take_lines(&mut self, lines: &str) {
      for line in lines.lines() {
         let Some((find, replace)) = line.rsplit_once("=>") else {
            continue;
         };
         let find = find.trim();
         if find.is_empty() {
            continue;
         }
         let regex = find
            .strip_prefix('/')
            .and_then(|rest| rest.rsplit_once('/'))
            .is_some_and(|(source, letters)| {
               !source.is_empty() && letters.chars().all(|letter| letter.is_ascii_lowercase())
            });
         let kind = if regex { Kind::Regex } else { Kind::Simple };
         let mut rule = Rule::empty(self.next());
         find.clone_into(&mut rule.find);
         replace.clone_into(&mut rule.replace);
         self.lists[kind as usize].push(rule);
      }
      for kind in Kind::ALL {
         if !self.list(kind).is_empty() {
            self.add(kind);
            self.save(kind);
         }
      }
   }

   const fn next(&mut self) -> u32 {
      self.given += 1;
      self.given
   }

   pub fn list(&self, kind: Kind) -> &[Rule] {
      &self.lists[kind as usize]
   }

   pub fn find(&self, id: u32) -> Option<(Kind, usize)> {
      Kind::ALL.into_iter().find_map(|kind| {
         let at = self.list(kind).iter().position(|rule| rule.id == id)?;
         Some((kind, at))
      })
   }

   /// Whether the last rule has nothing to find, so another needn't be added.
   pub fn last_is_empty(&self, kind: Kind) -> bool {
      self
         .list(kind)
         .last()
         .is_some_and(|rule| rule.find.is_empty())
   }

   fn compile(&mut self, kind: Kind) {
      self.patterns[kind as usize] = self
         .list(kind)
         .iter()
         .map(|rule| {
            if rule.find.is_empty() {
               return None;
            }
            match kind {
               Kind::Simple => Pattern::parse(&escape(&rule.find), PatternFlags::GLOBAL),
               Kind::Regex => regex(&rule.find),
            }
            .ok()
         })
         .collect();
   }

   fn save(&self, kind: Kind) {
      let json = list_json(self.list(kind), None);
      if let Err(err) = storage::set(kind.key(), &json) {
         write(
            Level::Warn,
            &format!("saving {}: {}", kind.key(), err.name()),
         );
      }
   }

   fn changed(&mut self, kind: Kind) {
      self.compile(kind);
      self.save(kind);
   }

   /// Adds an empty rule and returns its id.
   pub fn add(&mut self, kind: Kind) -> u32 {
      let id = self.next();
      self.lists[kind as usize].push(Rule::empty(id));
      self.changed(kind);
      id
   }

   pub fn remove(&mut self, kind: Kind, at: usize) {
      if at < self.list(kind).len() {
         self.lists[kind as usize].remove(at);
         self.changed(kind);
      }
   }

   pub fn change(&mut self, kind: Kind, at: usize, change: impl FnOnce(&mut Rule)) {
      if let Some(rule) = self.lists[kind as usize].get_mut(at) {
         change(rule);
         self.changed(kind);
      }
   }

   /// Drops every rule emptied by editing, but the last one. Returns whether
   /// there was any.
   pub fn tidy(&mut self, kind: Kind) -> bool {
      let list = &mut self.lists[kind as usize];
      let last = list.last().map(|rule| rule.id);
      let before = list.len();
      list.retain(|rule| !rule.blank() || Some(rule.id) == last);
      let dropped = list.len() != before;
      if dropped {
         self.changed(kind);
      }
      dropped
   }

   /// Whether any rule changes what other people wrote.
   pub fn reads_others(&self) -> bool {
      self
         .lists
         .iter()
         .flatten()
         .any(|rule| !rule.find.is_empty() && rule.scope != MINE)
   }

   pub fn apply(&self, text: &str, scope: &str) -> String {
      if text.is_empty() {
         return String::new();
      }
      let mut text = text.to_owned();
      for kind in Kind::ALL {
         let patterns = &self.patterns[kind as usize];
         for (rule, pattern) in self.list(kind).iter().zip(patterns) {
            let Some(pattern) = pattern.as_ref().filter(|_| rule.runs_on(&text, scope)) else {
               continue;
            };
            let replace = rule.replace.replace("\\n", "\n");
            text = match kind {
               Kind::Simple => {
                  unpadded(&pattern.replace(&format!(" {text} "), &replace)).to_owned()
               },
               Kind::Regex => pattern.replace(&text, &replace),
            };
         }
      }
      text.trim().to_owned()
   }

   /// The rules as the file the original exports.
   pub fn export(&self) -> String {
      let lists = Kind::ALL.map(|kind| {
         format!(
            "    \"{}\": {}",
            kind.key(),
            list_json(self.list(kind), Some(1))
         )
      });
      format!("{{\n{}\n}}", lists.join(",\n"))
   }

   /// Adds the rules of an exported file, none when it isn't one.
   pub fn import(&mut self, text: &str) -> Option<()> {
      let file = Value::parse(text).filter(|file| file.kind() != JsonKind::Null)?;
      let mut lists = [Vec::new(), Vec::new()];
      for kind in Kind::ALL {
         let Some(list) = file
            .get(kind.key())
            .filter(|list| list.kind() != JsonKind::Null)
         else {
            continue;
         };
         if list.kind() != JsonKind::Array {
            return None;
         }
         lists[kind as usize] = list.items();
      }
      for (kind, list) in Kind::ALL.into_iter().zip(lists) {
         self.lists[kind as usize].retain(|rule| !rule.find.is_empty());
         for value in &list {
            let rule = Rule::read(self.next(), value);
            if !rule.find.is_empty() {
               self.lists[kind as usize].push(rule);
            }
         }
         self.add(kind);
      }
      Some(())
   }
}

/// `rules` as JSON, indented by four spaces from `depth` on when it is given.
fn list_json(rules: &[Rule], depth: Option<usize>) -> String {
   if rules.is_empty() {
      return "[]".to_owned();
   }
   let line = |more: usize| {
      depth.map_or_else(String::new, |depth| {
         format!("\n{}", "    ".repeat(depth + more))
      })
   };
   let colon = if depth.is_some() { ": " } else { ":" };
   let rules = rules
      .iter()
      .map(|rule| {
         let fields = rule
            .fields()
            .map(|(key, value)| format!("{}\"{key}\"{colon}{}", line(2), value.to_json()));
         format!("{}{{{}{}}}", line(1), fields.join(","), line(1))
      })
      .collect::<Vec<_>>();
   format!("[{}{}]", rules.join(","), line(0))
}
