mod engine;

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::BTreeMap,
};

use engine::{
   Engine,
   LONGEST,
   Sensitivity,
};
use exports::sunbird::plugin::messages_handler::Verdict;
use sunbird::plugin::{
   json::Value as Json,
   log::{
      Level,
      write as log_write,
   },
   messages::{
      SendHook,
      hook_send,
   },
   regex::{
      Pattern,
      PatternFlags,
   },
   settings::{
      self,
      Choice,
      Kind,
      Select,
      Spec,
      SwitchSpec,
      Value,
   },
   storage,
   types::{
      Icon,
      Place,
   },
   ui::toast,
};

const SEND_TAG: u32 = 1;
const LEARNED_KEY: &str = "learned";
/// Learned words go to disk every few messages rather than on each one.
const SAVE_EVERY: u32 = 5;

const SENSITIVITY: &str = "sensitivity";
const CAPITALIZE: &str = "capitalizeSentences";
const LEARN: &str = "learnFromMessages";
const DICTIONARY: &str = "dictionary";
const FORGET: &str = "forget";

const LAUGH: &str = r"^(?:(?:a?ha){2,}h?|(?:he){2,}h?|(?:ja){2,}|(?:ha|he|hi)+|l+o+l+(?:o+l+)*|l+m+a+o+|l+m+f+a+o+|x+d+|h+m+|u+g+h+|a+h+|o+h+|w+o+w+|b+r+u+h+|h+u+h+|m+h?m+|e+h+|a+w+|y+a+y+|o+o+f+|u+h+|e+r+m+|z+)$";
/// Characters next to a word that mark it as a mention, emoji, path, number or markup.
const BLOCKED_NEAR: &str = "@#:<>/\\_=$%^&*+~|[]{}";
const STRIP: [&str; 5] = [r"```[\s\S]*?```", r"`[^`]*`", r"<[^>]+>", r"https?:\/\/\S+", r"[@#:]\S+"];
const TOKENS: &str = r"[\p{L}\p{M}\d_'’]+";

#[derive(sunbird_sdk::FromJson, sunbird_sdk::ToJson, Default)]
struct Learned {
   unigrams: BTreeMap<String, u32>,
   bigrams:  BTreeMap<String, u32>,
}

struct Options {
   sensitivity: Sensitivity,
   capitalize:  bool,
   learn:       bool,
}

struct State {
   engine:  Engine,
   options: Options,
   unsaved: u32,
   _hook:   SendHook,
}

thread_local! {
   static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
   static LAUGH_PATTERN: Option<Pattern> = Pattern::parse(LAUGH, PatternFlags::empty()).ok();
   static CLEANERS: Option<(Vec<Pattern>, Pattern)> = cleaners();
   static WARNED: Cell<bool> = const { Cell::new(false) };
}

fn cleaners() -> Option<(Vec<Pattern>, Pattern)> {
   let strip = STRIP
      .iter()
      .map(|source| Pattern::parse(source, PatternFlags::GLOBAL))
      .collect::<Result<Vec<_>, _>>()
      .ok()?;
   let tokens = Pattern::parse(TOKENS, PatternFlags::GLOBAL | PatternFlags::UNICODE).ok()?;
   Some((strip, tokens))
}

fn is_laugh(word: &str) -> bool {
   LAUGH_PATTERN.with(|pattern| pattern.as_ref().is_some_and(|pattern| !pattern.find(word).is_empty()))
}

fn switch(key: &str, default: bool) -> bool {
   match settings::get(key) {
      Value::Switch(on) => on,
      _ => default,
   }
}

fn read_options() -> Options {
   let sensitivity = match settings::get(SENSITIVITY) {
      Value::Text(value) if value == "aggressive" => Sensitivity::Aggressive,
      _ => Sensitivity::Modest,
   };
   Options {
      sensitivity,
      capitalize: switch(CAPITALIZE, false),
      learn: switch(LEARN, true),
   }
}

fn dictionary() -> String {
   match settings::get(DICTIONARY) {
      Value::Text(text) => text,
      _ => String::new(),
   }
}

fn apply_dictionary(engine: &mut Engine, text: &str) {
   engine.set_user_words(text.split(|c: char| c.is_whitespace() || c == ','));
}

fn define_settings() {
   let switch_spec = |key: &str, title: &str, description: &str, default: bool| Spec {
      key:         key.to_owned(),
      title:       title.to_owned(),
      description: Some(description.to_owned()),
      kind:        Kind::Switch(SwitchSpec {
         default,
         holds: None,
      }),
   };
   settings::define(&[
      Spec {
         key:         SENSITIVITY.to_owned(),
         title:       "How sure".to_owned(),
         description: Some("How sure it must be before it fixes a word".to_owned()),
         kind:        Kind::Select(Select {
            options: vec![
               Choice {
                  value: "modest".to_owned(),
                  label: "Very sure".to_owned(),
               },
               Choice {
                  value: "aggressive".to_owned(),
                  label: "Fairly sure".to_owned(),
               },
            ],
            default: "modest".to_owned(),
         }),
      },
      switch_spec(CAPITALIZE, "Capitalize sentences", "Starts each sentence with a capital letter", false),
      switch_spec(
         LEARN,
         "Learn my words",
         "Learns the words you use, so fixes fit how you write",
         true,
      ),
      Spec {
         key:         DICTIONARY.to_owned(),
         title:       "My words".to_owned(),
         description: Some("Words never fixed and always suggested, one per line, written as you want them".to_owned()),
         kind:        Kind::Multiline(String::new()),
      },
      Spec {
         key:         FORGET.to_owned(),
         title:       "Forget learned words".to_owned(),
         description: Some("Clears what it learned from your messages".to_owned()),
         kind:        Kind::Button(Some(Icon::Mana("Trash".to_owned()))),
      },
   ]);
}

fn load_learned(engine: &mut Engine) {
   let Some(saved) = storage::get(LEARNED_KEY) else {
      return;
   };
   let Some(learned) = Json::parse(&saved).and_then(Learned::from_json) else {
      log_write(Level::Warn, "Saved learned words were unreadable and were skipped");
      return;
   };
   let pairs = learned
      .bigrams
      .into_iter()
      .filter_map(|(key, n)| {
         let (prev, word) = key.split_once(' ')?;
         Some((prev.to_owned(), word.to_owned(), n))
      })
      .collect();
   engine.import_learned(learned.unigrams.into_iter().collect(), pairs);
}

fn save_learned(engine: &Engine) {
   let (words, pairs) = engine.learned();
   let learned = Learned {
      unigrams: words.into_iter().map(|(word, n)| (word.to_owned(), n)).collect(),
      bigrams:  pairs.into_iter().collect(),
   };
   if let Err(err) = storage::set(LEARNED_KEY, &learned.to_json())
      && !WARNED.replace(true)
   {
      log_write(Level::Warn, &format!("Could not save learned words ({err:?})"));
   }
}

fn is_word_char(c: char) -> bool {
   c.is_alphabetic() || c == '\'' || c == '\u{2019}'
}

/// Code blocks and inline code, which are never touched. An unclosed one runs to the end.
fn protected(chars: &[char]) -> Vec<bool> {
   let mut out = vec![false; chars.len()];
   let fence = |at: usize| chars.get(at..at + 3).is_some_and(|s| s == ['`'; 3]);
   let mut i = 0;
   while i < chars.len() {
      let end = if fence(i) {
         (i + 3..chars.len()).find(|&j| fence(j)).map_or(chars.len(), |j| j + 3)
      } else if chars[i] == '`' {
         (i + 1..chars.len()).find(|&j| chars[j] == '`').map_or(chars.len(), |j| j + 1)
      } else {
         i += 1;
         continue;
      };
      out[i..end].fill(true);
      i = end;
   }
   out
}

/// Mentions, emoji, links, file names and the like, judged by the text around the word.
fn blocked(before: &str, word: &str, after: &str) -> bool {
   let near = |text: &str| text.chars().any(|c| c.is_ascii_digit() || BLOCKED_NEAR.contains(c));
   if near(before) || near(after) {
      return true;
   }
   let mut tail = after.chars();
   if tail.next() == Some('.') && tail.next().is_some_and(char::is_alphabetic) {
      return true;
   }
   let mut head = before.chars().rev();
   if head.next() == Some('.') && head.next().is_some_and(char::is_alphabetic) {
      return true;
   }
   let chunk = format!("{before}{word}{after}").to_lowercase();
   chunk.contains("http:") || chunk.contains("https:") || chunk.contains("www.")
}

/// The word before the caret in the same sentence, and whether a sentence starts here.
fn context(before: &str) -> (Option<String>, bool) {
   let trimmed = before.trim_end();
   let line_start = before
      .trim_end_matches([' ', '\t'])
      .ends_with('\n');
   let sentence_start = trimmed.is_empty() || trimmed.ends_with(['.', '!', '?']) || line_start;
   if sentence_start {
      return (None, true);
   }
   let rest = before.trim_end_matches([' ', '\t', ',']);
   let start = rest
      .char_indices()
      .rev()
      .take_while(|(_, c)| is_word_char(*c))
      .last()
      .map(|(at, _)| at);
   (start.map(|start| rest[start..].to_owned()), false)
}

fn looks_foreign(engine: &Engine, text: &str) -> bool {
   let words: Vec<&str> = text
      .split(|c: char| !is_word_char(c))
      .filter(|word| !word.is_empty())
      .collect();
   if words.len() < 6 {
      return false;
   }
   let unknown = words.iter().filter(|word| !engine.is_known(word)).count();
   unknown * 5 > words.len() * 3
}

fn starts_lower(word: &str) -> bool {
   word.chars().next().is_some_and(char::is_lowercase) && !word.chars().any(char::is_uppercase)
}

fn correct(engine: &Engine, options: &Options, text: &str) -> Option<String> {
   if looks_foreign(engine, text) {
      return None;
   }
   let chars: Vec<char> = text.chars().collect();
   let shielded = protected(&chars);
   let mut out = String::with_capacity(text.len());
   let mut changed = false;
   let mut i = 0;
   while i < chars.len() {
      if shielded[i] || !is_word_char(chars[i]) {
         out.push(chars[i]);
         i += 1;
         continue;
      }
      let end = (i..chars.len())
         .find(|&j| shielded[j] || !is_word_char(chars[j]))
         .unwrap_or(chars.len());
      let word: String = chars[i..end].iter().collect();
      let chunk_start = (0..i).rev().find(|&j| chars[j].is_whitespace()).map_or(0, |j| j + 1);
      let chunk_end = (end..chars.len()).find(|&j| chars[j].is_whitespace()).unwrap_or(chars.len());
      let before: String = chars[chunk_start..i].iter().collect();
      let after: String = chars[end..chunk_end].iter().collect();
      let mut fixed = None;
      if word.chars().count() <= LONGEST && !blocked(&before, &word, &after) {
         let (prev, sentence_start) = context(&out);
         let capitalize = options.capitalize && sentence_start;
         fixed = engine.fix(&word, prev.as_deref(), options.sensitivity, capitalize);
         if fixed.is_none() && capitalize && starts_lower(&word) && engine.is_known(&word) {
            let mut letters = word.chars();
            fixed = letters.next().map(|first| first.to_uppercase().chain(letters).collect());
         }
      }
      match fixed {
         Some(fixed) => {
            out.push_str(&fixed);
            changed = true;
         },
         None => out.push_str(&word),
      }
      i = end;
   }
   changed.then_some(out)
}

/// Word pairs from a sent message, as the user wrote them.
fn message_pairs(text: &str) -> Vec<(Option<String>, String)> {
   CLEANERS.with(|cleaners| {
      let Some((strip, tokens)) = cleaners else {
         return Vec::new();
      };
      let clean = strip.iter().fold(text.to_owned(), |text, pattern| pattern.replace(&text, " "));
      let mut pairs = Vec::new();
      for sentence in clean.split(['.', '!', '?', '\n']) {
         let mut prev: Option<String> = None;
         for found in tokens.find(sentence) {
            let (Ok(start), Ok(end)) = (usize::try_from(found.whole.start), usize::try_from(found.whole.end)) else {
               continue;
            };
            let Some(token) = sentence.get(start..end) else {
               continue;
            };
            let word = token.trim_matches(['_', '\'', '\u{2019}']);
            if word.is_empty() || word.contains(|c: char| c.is_ascii_digit() || c == '_') {
               prev = None;
               continue;
            }
            pairs.push((prev.replace(word.to_owned()), word.to_owned()));
         }
      }
      pairs
   })
}

fn learn(engine: &mut Engine, text: &str) {
   let mut skipped: Option<String> = None;
   for (prev, word) in message_pairs(text) {
      if !engine.is_known(&word) {
         skipped = Some(word);
         continue;
      }
      let prev = prev.filter(|prev| skipped.as_ref() != Some(prev));
      engine.learn(prev.as_deref(), &word);
      skipped = None;
   }
}

struct Autocorrect;

#[sunbird_sdk::plugin(
   grants: [messages],
   description: "Fixes typos in the messages you send, and learns the words you use",
   version: "1.0.0",
   author: "Cindercord",
)]
impl Plugin for Autocorrect {
   async fn init() -> Result<(), String> {
      define_settings();
      let mut engine = Engine::new(is_laugh);
      apply_dictionary(&mut engine, &dictionary());
      load_learned(&mut engine);
      let hook = hook_send(SEND_TAG);
      STATE.with_borrow_mut(|state| {
         *state = Some(State {
            engine,
            options: read_options(),
            unsaved: 0,
            _hook: hook,
         });
      });
      Ok(())
   }

   async fn setting_changed(key: String, value: Value) {
      STATE.with_borrow_mut(|state| {
         let Some(state) = state.as_mut() else {
            return;
         };
         if key == DICTIONARY {
            let text = match value {
               Value::Text(text) => text,
               _ => String::new(),
            };
            apply_dictionary(&mut state.engine, &text);
         } else {
            state.options = read_options();
         }
      });
   }

   async fn setting_pressed(key: String) {
      if key != FORGET {
         return;
      }
      STATE.with_borrow_mut(|state| {
         if let Some(state) = state.as_mut() {
            state.engine.forget();
            state.unsaved = 0;
         }
      });
      storage::delete(LEARNED_KEY);
      toast("Forgot your learned words");
   }

   fn send(_tag: u32, text: String, _place: Place) -> Verdict {
      if text.starts_with('/') {
         return Verdict::Keep;
      }
      STATE.with_borrow_mut(|state| {
         let Some(state) = state.as_mut() else {
            return Verdict::Keep;
         };
         let fixed = correct(&state.engine, &state.options, &text);
         if state.options.learn {
            learn(&mut state.engine, fixed.as_deref().unwrap_or(&text));
            state.unsaved += 1;
            if state.unsaved >= SAVE_EVERY {
               state.unsaved = 0;
               save_learned(&state.engine);
            }
         }
         fixed.map_or(Verdict::Keep, Verdict::Replace)
      })
   }
}
