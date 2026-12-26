//! How well a command answers what is typed.

use crate::{
   commands::Command,
   store::Store,
};

pub fn fuzzy(query: &str, text: &str) -> f64 {
   let query = query.trim().to_lowercase();
   let text = text.to_lowercase();
   if query.is_empty() || text.is_empty() {
      return 0.0;
   }
   let long = |text: &str| text.chars().count() as f64;
   if text == query {
      return 1000.0;
   }
   if text.starts_with(&query) {
      return 800.0 + (60.0 - long(&text)).max(0.0);
   }
   if let Some(at) = text.find(&format!(" {query}")) {
      return 650.0 - long(&text[..at]).min(100.0);
   }
   if let Some(at) = text.find(&query) {
      return 450.0 - long(&text[..at]).min(200.0);
   }
   let mut letters = text.chars().enumerate();
   let (mut first, mut last) = (None, 0);
   for wanted in query.chars() {
      let Some((at, _)) = letters.find(|(_, letter)| *letter == wanted) else {
         return 0.0;
      };
      first.get_or_insert(at);
      last = at + 1;
   }
   let span = (last - first.unwrap_or(0)) as f64;
   100.0 + (long(&query) / span * 100.0).round()
}

/// The commands that answer `query`, the best first.
pub fn commands(query: &str, all: Vec<Command>, store: &Store) -> Vec<Command> {
   let mut ranked = all
      .into_iter()
      .filter_map(|command| {
         let mut score = fuzzy(query, &command.title);
         if let Some(alias) = store.aliases.get(&command.id) {
            score = score.max(fuzzy(query, alias) * 1.3);
         }
         for keyword in command.keywords {
            score = score.max(fuzzy(query, keyword) * 0.7);
         }
         if let Some(subtitle) = &command.subtitle {
            score = score.max(fuzzy(query, subtitle) * 0.4);
         }
         score = score.max(fuzzy(query, command.section) * 0.3);
         if score <= 0.0 {
            return None;
         }
         score += store.frecency(&command.id) * 8.0;
         if store.pins.contains(&command.id) {
            score += 40.0;
         }
         Some((score, command))
      })
      .collect::<Vec<_>>();
   ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
   ranked.into_iter().map(|(_, command)| command).collect()
}

/// Those of `all` that match `query` by `score`, the best first, or all of
/// them without one.
pub fn filter<T>(query: &str, all: Vec<T>, score: impl Fn(&str, &T) -> f64) -> Vec<T> {
   let query = query.trim();
   if query.is_empty() {
      return all;
   }
   let mut found = all
      .into_iter()
      .map(|item| (score(query, &item), item))
      .filter(|(score, _)| *score > 0.0)
      .collect::<Vec<_>>();
   found.sort_by(|a, b| b.0.total_cmp(&a.0));
   found.into_iter().map(|(_, item)| item).collect()
}
