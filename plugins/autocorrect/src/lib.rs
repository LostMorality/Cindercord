//! Autocorrect while typing in the message box: fixes a typo when the word
//! ends, shows suggestions and next-word guesses in a strip over the box, and
//! learns the words you use. Built on the `composer` surface: the strip is the
//! box's overlay line, and every shortcut runs through its key filter.

mod engine;
mod lists;
mod names;
mod panel;

use std::{
   cell::RefCell,
   collections::{
      BTreeMap,
      HashSet,
   },
};

use engine::{
   Engine,
   Kind as Found,
   Sensitivity,
};
use exports::sunbird::plugin::{
   messages_handler::Verdict,
   ui_handler::Event,
};
use panel::Ask;
use sunbird::plugin::{
   files,
   host::{
      Platform,
      defer,
      now,
      running_on,
      sleep,
   },
   json::Value as Json,
   log::{
      Level,
      write as log_write,
   },
   messages::{
      SendHook,
      hook_send,
   },
   plugins::open_settings,
   regex::{
      Pattern,
      PatternFlags,
   },
   settings::{
      self,
      Choice,
      Field,
      FieldKind,
      Kind,
      Select,
      SwitchSpec,
      Value,
   },
   storage,
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Choice as DialogChoice,
      choose,
      current_place,
      toast,
   },
};
use sunbird_sdk::{
   ComposerKind,
   ComposerOp,
   MenusKind,
   PluginStoreOp,
   Surface,
};

const SEND_TAG: u32 = 1;
const DRAFT_TAG: u32 = 2;
const KEY_TAG: u32 = 3;
const POPUP_TAG: u32 = 4;
const MENU_TAG: u32 = 5;
const LISTS_TAG: u32 = 6;
const SPELL_TAG: u32 = 7;
const SHARE_TAG: u32 = 8;

const LEARNED_KEY: &str = "learned";
const REVERTS_KEY: &str = "reverts";
const ADDED_KEY: &str = "added";
const FIXED_KEY: &str = "fixed";
const WORDS_KEY: &str = "words";
const BLOCKED_KEY: &str = "blocked";
/// The words this plugin put into Discord's dictionary, so removing one never
/// deletes a word the user added there themselves.
const SYNCED_KEY: &str = "synced";
/// Words go to Discord's spellcheck in small batches so a big list never
/// freezes the app, and with a breather in milliseconds in between.
const SHARED_AT_ONCE: usize = 16;
const BETWEEN_SHARES: u32 = 50;
/// The longest word Discord's spellcheck takes from a plugin, in bytes.
const SHARED_LONGEST: usize = 200;
/// Discord takes no words before it has drawn a message box.
const SHARE_AGAIN: u32 = 5_000;
/// The word lists of the old settings page as they were taken over last.
const TAKEN_KEY: &str = "taken";
/// How long the names of the people around are good for, in milliseconds.
const NAMES_TTL: u64 = 60_000;
/// Learned words go to disk every few messages rather than on each one.
const SAVE_EVERY: u32 = 5;
/// Words read from the dictionary setting or taken from one file.
const IMPORT_MAX: usize = 20_000;
const IMPORT_MAX_BYTES: usize = 5 * 1024 * 1024;
const LICENSE_NOTE: &str = "Word and word-pair frequencies (including the built-in core list) come from SymSpell by \
                            Wolf Garbe, https://github.com/wolfgarbe/SymSpell, MIT License, Copyright (c) 2018 Wolf \
                            Garbe. SymSpell built them from Google Books Ngram counts intersected with SCOWL.";

const MODE: &str = "mode";
const SENSITIVITY: &str = "sensitivity";
const NEXT_WORD: &str = "nextWord";
const CAPITALIZE: &str = "capitalizeSentences";
const TAB_ACCEPTS: &str = "tabAccepts";
const EDIT_MESSAGES: &str = "editMessages";
const KEY_HINTS: &str = "keyHints";
const POSITION: &str = "position";
const LEARN: &str = "learnFromMessages";
const SHARE: &str = "shareWithDiscord";
/// Lists older versions kept as settings, and an import from Equicord still
/// fills.
const DICTIONARY: &str = "dictionary";
const NEVER_SUGGEST: &str = "neverSuggest";
const PANEL: &str = "dictionaryPanel";
/// The rows of the message box menu.
const MODES: [(&str, &str, Mode); 3] = [
   ("auto", "Fix typos", Mode::Auto),
   ("suggest", "Suggestions only", Mode::Suggest),
   ("off", "Off", Mode::Off),
];

const LAUGH: &str = r"^(?:(?:a?ha){2,}h?|(?:he){2,}h?|(?:ja){2,}|(?:ha|he|hi)+|l+o+l+(?:o+l+)*|l+m+a+o+|l+m+f+a+o+|x+d+|h+m+|u+g+h+|a+h+|o+h+|w+o+w+|b+r+u+h+|h+u+h+|m+h?m+|e+h+|a+w+|y+a+y+|o+o+f+|u+h+|e+r+m+|z+)$";
/// Characters next to a word that mark it as a mention, emoji, path, number or markup.
const BLOCKED_NEAR: &str = "@#:<>/\\_=$%^&*+~|[]{}";
const STRIP: [&str; 5] = [r"```[\s\S]*?```", r"`[^`]*`", r"<[^>]+>", r"https?:\/\/\S+", r"[@#:]\S+"];
const TOKENS: &str = r"[\p{L}\p{M}\d_'’]+";
/// Keys that end a word and fix it in "Fix typos" mode.
const BOUNDARY: [&str; 7] = [" ", ".", ",", "!", "?", ";", ")"];
/// Punctuation that takes the place of a picked suggestion's own space.
const SWALLOW: [&str; 4] = [".", ",", "!", "?"];

#[derive(sunbird_sdk::FromJson, sunbird_sdk::ToJson, Default)]
struct Learned {
   unigrams: BTreeMap<String, u32>,
   bigrams:  BTreeMap<String, u32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
   Auto,
   Suggest,
   Off,
}

struct Options {
   mode:          Mode,
   sensitivity:   Sensitivity,
   next_word:     bool,
   capitalize:    bool,
   tab_accepts:   bool,
   edit_messages: bool,
   key_hints:     bool,
   place:         &'static str,
   learn:         bool,
   share:         bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotKind {
   Literal,
   Fix,
   Suggestion,
   Typed,
   Prediction,
   Undo,
}

struct Slot {
   kind:   SlotKind,
   insert: String,
}

/// What the strip shows for the word at the caret. Offsets are UTF-16, as
/// the composer gives them.
struct View {
   slots:      Vec<Slot>,
   primary:    usize,
   word:       String,
   start:      usize,
   end:        usize,
   /// Nothing follows the word on its line, so a picked slot gets a space.
   line_ended: bool,
   key:        String,
}

/// The last fix made on a word boundary, undone by Backspace or Ctrl+Z
/// while the caret still sits right after it.
struct LastFix {
   start:    usize,
   original: String,
   fixed:    String,
   sep:      String,
}

/// A row of a chip's right-click menu.
enum MenuAction {
   Add(String),
   Block(String),
   Settings,
}

/// The draft as the composer reports it.
struct Draft {
   text:      String,
   selection: (usize, usize),
   editing:   bool,
   /// The box it is in when that isn't the message box: its id, and whether it
   /// still has the focus.
   field:     Option<(String, bool)>,
}

/// The word around the caret, in bytes of the draft.
struct AtCaret {
   word:   String,
   start:  usize,
   /// The draft up to the caret.
   all:    String,
   /// The line before the word and after it.
   before: String,
   after:  String,
}

struct State {
   engine:       Engine,
   /// The user's own words and the ones never suggested, as they were added.
   words:        Vec<String>,
   blocked:      Vec<String>,
   /// Whether the words, or the never suggested ones, are still to be saved
   /// after a failure.
   words_due:    bool,
   blocked_due:  bool,
   /// Whether this Discord's own spellcheck can be taught words.
   shares:       bool,
   /// The words it was taught, the ones it is still to hear of, and whether
   /// some are on their way.
   synced:       Vec<String>,
   to_share:     Vec<String>,
   sharing:      bool,
   /// The full word list, or its pairs, could not be downloaded.
   lists_failed: bool,
   loading:      bool,
   /// Where the names of the people around are from, and when they were read.
   names_from:   Option<(Option<u64>, u64)>,
   options:      Options,
   mac:          bool,
   unsaved:      u32,
   fixed:        u64,
   shown_fixed:  u64,
   last_fix:     Option<LastFix>,
   /// Where a picked slot's own space ends.
   auto_space:   Option<usize>,
   /// Words kept as typed for this message, by view key.
   kept:         HashSet<String>,
   dismissed:    Option<String>,
   strip_on:     bool,
   /// What the open right-click menu's rows do.
   menu:         Vec<MenuAction>,
   _hook:        SendHook,
   _listeners:   Vec<Listener>,
}

thread_local! {
   static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
   /// The id of the box being written in when that isn't the message box.
   static FIELD: RefCell<Option<String>> = const { RefCell::new(None) };
   static LAUGH_PATTERN: Option<Pattern> = Pattern::parse(LAUGH, PatternFlags::empty()).ok();
   static CLEANERS: Option<(Vec<Pattern>, Pattern)> = cleaners();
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

fn quote(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for c in text.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\n' => out.push_str("\\n"),
         '\r' => out.push_str("\\r"),
         '\t' => out.push_str("\\t"),
         c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

fn switch(key: &str, default: bool) -> bool {
   match settings::get(key) {
      Value::Switch(on) => on,
      _ => default,
   }
}

fn text_setting(key: &str) -> String {
   match settings::get(key) {
      Value::Text(text) => text,
      _ => String::new(),
   }
}

fn read_options() -> Options {
   let mode = match text_setting(MODE).as_str() {
      "suggest" => Mode::Suggest,
      "off" => Mode::Off,
      _ => Mode::Auto,
   };
   let sensitivity = match text_setting(SENSITIVITY).as_str() {
      "aggressive" => Sensitivity::Aggressive,
      _ => Sensitivity::Modest,
   };
   Options {
      mode,
      sensitivity,
      next_word: switch(NEXT_WORD, true),
      capitalize: switch(CAPITALIZE, false),
      tab_accepts: switch(TAB_ACCEPTS, false),
      edit_messages: switch(EDIT_MESSAGES, true),
      key_hints: switch(KEY_HINTS, true),
      place: match text_setting(POSITION).as_str() {
         "right" => "right",
         "left" => "left",
         "center" => "center",
         _ => "word",
      },
      learn: switch(LEARN, true),
      share: switch(SHARE, true),
   }
}

/// A word a list may hold: letters, apostrophes and hyphens, with a letter.
fn list_word(word: &str) -> bool {
   let count = word.chars().count();
   (1..=40).contains(&count)
      && word.chars().any(char::is_alphabetic)
      && word
         .chars()
         .all(|c| c.is_alphabetic() || mark(c) || matches!(c, '\'' | '\u{2019}' | '-'))
}

/// What a line of a word list holds: only the first column counts, so lists
/// with counts, tabs or commas work, `.dic` flags (`apple/SM`) drop and a
/// bullet is skipped.
fn first_column(line: &str) -> Option<&str> {
   let mut fields = line
      .trim()
      .split(['\t', ',', ';', ' ', '/'])
      .filter(|field| !field.is_empty());
   let first = fields.next()?;
   if first.chars().all(|c| matches!(c, '-' | '*' | '•')) {
      return fields.next();
   }
   Some(first)
}

/// The words of a list with one word per line.
fn list_words(text: &str) -> Vec<String> {
   text
      .lines()
      .filter_map(first_column)
      .filter(|word| list_word(word))
      .take(IMPORT_MAX)
      .map(str::to_owned)
      .collect()
}

/// The page of older versions, which makes their word lists readable.
fn define_old_lists() {
   settings::define_page(&[DICTIONARY, NEVER_SUGGEST].map(|key| {
      Field {
         key:         key.to_owned(),
         title:       String::new(),
         description: None,
         kind:        FieldKind::Basic(Kind::Multiline(String::new())),
      }
   }));
}

fn define_settings(shares: bool) {
   let field = |key: &str, title: &str, description: &str, kind: FieldKind| {
      Field {
         key: key.to_owned(),
         title: title.to_owned(),
         description: (!description.is_empty()).then(|| description.to_owned()),
         kind,
      }
   };
   let basic = |key: &str, title: &str, description: &str, kind: Kind| {
      field(key, title, description, FieldKind::Basic(kind))
   };
   let switch_spec = |key: &str, title: &str, description: &str, default: bool| {
      basic(
         key,
         title,
         description,
         Kind::Switch(SwitchSpec {
            default,
            holds: None,
         }),
      )
   };
   let choice = |value: &str, label: &str| Choice {
      value: value.to_owned(),
      label: label.to_owned(),
   };
   let mut fields = vec![
      basic(
         MODE,
         "Mode",
         "What happens while you type. It knows English words only.",
         Kind::Select(Select {
            options: vec![
               choice("auto", "Fix typos when I press space"),
               choice("suggest", "Only show suggestions"),
               choice("off", "Off"),
            ],
            default: "auto".to_owned(),
         }),
      ),
      basic(
         SENSITIVITY,
         "Sensitivity",
         "How sure it has to be before fixing a word for you.",
         Kind::Select(Select {
            options: vec![
               choice("modest", "Very sure (fewer fixes)"),
               choice("aggressive", "Fairly sure (more fixes)"),
            ],
            default: "modest".to_owned(),
         }),
      ),
      switch_spec(
         NEXT_WORD,
         "Next Word",
         "Suggest the next word after you type a space.",
         true,
      ),
      switch_spec(
         CAPITALIZE,
         "Capitalize Sentences",
         "Capitalize the first word of a sentence when fixing it.",
         false,
      ),
      switch_spec(TAB_ACCEPTS, "Tab Accepts", "Tab picks the highlighted suggestion. The shortcut shown on the strip always works too.", false),
      switch_spec(EDIT_MESSAGES, "Edit Messages", "Also work when editing a message.", true),
      basic(
         POSITION,
         "Position",
         "Where the suggestions sit above the chat box.",
         Kind::Select(Select {
            options: vec![
               choice("word", "Above the word you're typing"),
               choice("right", "Right"),
               choice("left", "Left"),
               choice("center", "Center"),
            ],
            default: "word".to_owned(),
         }),
      ),
      switch_spec(KEY_HINTS, "Key Hints", "Show which key picks the highlighted suggestion.", true),
      switch_spec(
         LEARN,
         "Learn From Messages",
         "Learn which words you use from messages you send. This stays on your PC.",
         true,
      ),
   ];
   if shares {
      fields.push(switch_spec(
         SHARE,
         "Share With Discord",
         "Share your dictionary with Discord's spellcheck, so added words lose their red underline too.",
         true,
      ));
   }
   fields.push(field(PANEL, "Your dictionary", "Words here are never changed, and they show up as suggestions.", FieldKind::Notice(false)));
   settings::define_page(&fields);
}

fn saved_list(key: &str) -> Vec<String> {
   storage::get(key)
      .and_then(|saved| Json::parse(&saved))
      .map(|saved| saved.items().iter().filter_map(Json::text).collect())
      .unwrap_or_default()
}

fn save_list(key: &str, words: &[String]) -> bool {
   let list = words.iter().map(|word| quote(word)).collect::<Vec<_>>().join(",");
   let saved = storage::set(key, &format!("[{list}]"));
   let done = saved.is_ok();
   warn_save("the dictionary", saved);
   done
}

/// Adds the words of `list` that `held` lacks. How many there were.
fn join(held: &mut Vec<String>, list: impl IntoIterator<Item = String>) -> usize {
   let mut have: HashSet<String> = held.iter().cloned().collect();
   let before = held.len();
   for word in list {
      if have.insert(word.clone()) {
         held.push(word);
      }
   }
   held.len() - before
}

/// The dictionary and the never suggested words. What an older version or an
/// import from Equicord left in the settings joins them once.
fn load_words() -> (Vec<String>, Vec<String>) {
   let (mut words, mut blocked) = (saved_list(WORDS_KEY), saved_list(BLOCKED_KEY));
   define_old_lists();
   let old = [text_setting(DICTIONARY), text_setting(NEVER_SUGGEST)];
   let taken = saved_list(TAKEN_KEY);
   if taken != old && old.iter().any(|list| !list.is_empty()) {
      join(&mut words, list_words(&old[0]));
      join(&mut blocked, list_words(&old[1]).iter().map(|word| word.to_lowercase()));
      if save_list(WORDS_KEY, &words) && save_list(BLOCKED_KEY, &blocked) {
         save_list(TAKEN_KEY, &old);
      }
   }
   // Words added by undoing a fix were once kept apart.
   if let Some(added) = storage::get(ADDED_KEY).and_then(saved_text) {
      join(&mut words, list_words(&added));
      if save_list(WORDS_KEY, &words) {
         storage::delete(ADDED_KEY);
      }
   }
   (words, blocked)
}

fn with_state<T>(what: impl FnOnce(&mut State) -> T) -> Option<T> {
   STATE.with_borrow_mut(|state| state.as_mut().map(what))
}

/// Sends Discord's spellcheck the next words it is to hear of. What it says to
/// them brings the ones after.
async fn share_words() {
   loop {
      let batch = with_state(State::next_shared).unwrap_or_default();
      if batch.is_empty() {
         return;
      }
      if call_words(ComposerOp::SpellLearn, &batch) {
         return;
      }
      with_state(|state| state.to_share.splice(0..0, batch).count());
      sleep(SHARE_AGAIN).await;
   }
}

fn call_words(op: ComposerOp, words: &[String]) -> bool {
   let words = words.iter().map(|word| quote(word)).collect::<Vec<_>>().join(",");
   call(Surface::Composer.name(), op.name(), &format!("{{\"words\":[{words}]}}")).is_ok()
}

/// Whether the host takes `word`, as one it refuses has the whole batch refused.
fn can_share(word: &str) -> bool {
   !word.is_empty() && word.len() <= SHARED_LONGEST && !word.contains(char::is_whitespace)
}

fn same_word(a: &str, b: &str) -> bool {
   a.to_lowercase() == b.to_lowercase()
}

/// Reads the full lists and has them take the starter list's place.
async fn load_lists() {
   let start = with_state(|state| {
      let start = !state.loading && (!state.engine.is_full() || state.lists_failed);
      state.loading |= start;
      if start && std::mem::take(&mut state.lists_failed) {
         panel::status(state);
      }
      start
   });
   if start != Some(true) {
      return;
   }
   let lists = lists::load().await;
   let engine = lists
      .words
      .map(|words| Engine::full(&words, lists.pairs.as_deref().unwrap_or_default(), is_laugh));
   with_state(|state| {
      state.loading = false;
      state.lists_failed = lists.failed;
      if let Some(mut engine) = engine {
         engine.take_over(&mut state.engine);
         state.engine = engine;
      }
      panel::status(state);
   });
}

/// Reads the names of the people around anew once they are from somewhere
/// else or too old. Whether it did.
async fn refresh_names() -> bool {
   let place = current_place();
   let from = place.guild.or(place.channel);
   let old = with_state(|state| {
      let at = now();
      let old = state.options.mode != Mode::Off
         && state
            .names_from
            .is_none_or(|(place, read)| place != from || at.saturating_sub(read) > NAMES_TTL);
      if old {
         state.names_from = Some((from, at));
      }
      old
   });
   if old != Some(true) {
      return false;
   }
   let names = names::around(place).await;
   with_state(|state| {
      let still = state.names_from.is_some_and(|(place, _)| place == from);
      if still {
         state.engine.set_names(names);
      }
      still
   }) == Some(true)
}

async fn import_words() {
   let extensions = ["txt", "csv", "tsv", "dic"].map(str::to_owned).to_vec();
   let file = match files::open("Import".to_owned(), extensions).await {
      Ok(Some(file)) => file,
      Ok(None) => return,
      Err(err) => {
         log_write(Level::Warn, &format!("Could not read the word list: {err}"));
         panel::note("That file couldn't be read.");
         return;
      },
   };
   if file.bytes.len() > IMPORT_MAX_BYTES {
      panel::note("That file is too big. Pick a plain text list with one word per line.");
      return;
   }
   let text = String::from_utf8_lossy(&file.bytes);
   let (mut list, mut skipped, mut over) = (Vec::new(), 0usize, 0usize);
   for word in text
      .trim_start_matches('\u{feff}')
      .lines()
      .filter_map(first_column)
   {
      if !list_word(word) {
         skipped += 1;
      } else if list.len() < IMPORT_MAX {
         list.push(word.to_owned());
      } else {
         over += 1;
      }
   }
   if list.is_empty() || skipped > list.len() * 2 {
      panel::note(
         "That file doesn't look like a word list, so nothing was added. Use a plain text file \
          with one word per line.",
      );
      return;
   }
   let Some((added, saved)) = with_state(|state| state.add_words(list)) else {
      return;
   };
   let mut note = format!(
      "Added {} {}",
      panel::grouped(added as u64),
      if added == 1 { "word" } else { "words" }
   );
   if skipped > 0 {
      let lines = if skipped == 1 { "line" } else { "lines" };
      note.push_str(&format!(
         ", skipped {} {lines} that weren't words",
         panel::grouped(skipped as u64)
      ));
   }
   if over > 0 {
      note.push_str(&format!(
         ", stopped after the first 20,000 words, so {} more weren't added",
         panel::grouped(over as u64)
      ));
   }
   if !saved {
      note.push_str(", but your dictionary couldn't be saved");
   }
   panel::note(&format!("{note}."));
}

async fn export_words() {
   let words = with_state(|state| panel::sorted(&state.words)).unwrap_or_default();
   if words.is_empty() {
      return;
   }
   let saved = match files::save_as("autocorrect-dictionary.txt".to_owned()).await {
      Ok(Some(file)) => file.write(words.join("\n").into_bytes()).await,
      Ok(None) => Ok(()),
      Err(err) => Err(err),
   };
   if let Err(err) = saved {
      toast(&format!("Couldn't save the file: {}", err.name()));
   }
}

fn show_settings() {
   let opened = call(
      Surface::PluginStore.name(),
      PluginStoreOp::OpenSettings.name(),
      "{\"plugin\":\"autocorrect\"}",
   );
   if opened.is_err()
      && let Err(err) = open_settings()
   {
      toast(&format!("Couldn't open the settings: {err}"));
   }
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

fn warn_save(what: &str, result: Result<(), impl std::fmt::Debug>) {
   if let Err(err) = result {
      log_write(Level::Warn, &format!("Could not save {what} ({err:?})"));
   }
}

fn save_learned(engine: &Engine) {
   let (words, pairs) = engine.learned();
   let learned = Learned {
      unigrams: words.into_iter().map(|(word, n)| (word.to_owned(), n)).collect(),
      bigrams:  pairs.into_iter().collect(),
   };
   warn_save("learned words", storage::set(LEARNED_KEY, &learned.to_json()));
}

/// A text value saved as a JSON string.
fn saved_text(saved: String) -> Option<String> {
   Json::parse(&saved).and_then(String::from_json)
}

/// Undone fixes, one `typed\tfixed\tcount` per line.
fn load_reverts(engine: &mut Engine) {
   let Some(saved) = storage::get(REVERTS_KEY).and_then(saved_text) else {
      return;
   };
   let list = saved
      .lines()
      .filter_map(|line| {
         let mut fields = line.split('\t');
         let (typed, fixed, count) = (fields.next()?, fields.next()?, fields.next()?.parse().ok()?);
         Some((format!("{typed}\0{fixed}"), count))
      })
      .collect();
   engine.import_reverts(list);
}

fn save_reverts(engine: &Engine) {
   let text: Vec<String> = engine
      .reverts()
      .iter()
      .filter_map(|(key, count)| {
         let (typed, fixed) = key.split_once('\0')?;
         Some(format!("{typed}\t{fixed}\t{count}"))
      })
      .collect();
   warn_save("undone fixes", storage::set(REVERTS_KEY, &text.join("\n").to_json()));
}

fn save_fixed(fixed: u64) {
   warn_save("the fix count", storage::set(FIXED_KEY, &fixed.to_string()));
}

/// `\p{M}` for the combining marks that matter in Latin text.
fn mark(c: char) -> bool {
   matches!(c, '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{20d0}'..='\u{20ff}')
}

fn is_word_char(c: char) -> bool {
   c.is_alphabetic() || mark(c) || c == '\'' || c == '\u{2019}'
}

fn utf16_len(text: &str) -> usize {
   text.chars().map(char::len_utf16).sum()
}

/// The byte where UTF-16 offset `at` falls, if on a character boundary.
fn byte_at(text: &str, at: usize) -> Option<usize> {
   let mut units = 0;
   for (byte, c) in text.char_indices() {
      if units == at {
         return Some(byte);
      }
      if units > at {
         return None;
      }
      units += c.len_utf16();
   }
   (units == at).then_some(text.len())
}

fn parse_draft(payload: &str) -> Option<Draft> {
   let draft = Json::parse(payload)?;
   let text = draft.get("text")?.text()?;
   let selection = draft.get("selection")?.items();
   let point = |at: usize| selection.get(at).and_then(Json::unsigned).and_then(|n| usize::try_from(n).ok());
   Some(Draft {
      text,
      selection: (point(0)?, point(1)?),
      editing: draft.get("editing").and_then(|editing| editing.boolean()).unwrap_or(false),
      field: draft.get("field").and_then(|field| {
         Some((
            field.get("id")?.text()?,
            field.get("focused").and_then(|focused| focused.boolean()).unwrap_or(false),
         ))
      }),
   })
}

/// The `field` argument that has an operation act on the box being written in,
/// nothing for the message box.
fn field_arg() -> String {
   FIELD.with_borrow(|field| {
      field
         .as_ref()
         .map_or_else(String::new, |id| format!(",\"field\":{}", quote(id)))
   })
}

fn current_draft() -> Option<Draft> {
   let args = format!("{{{}}}", field_arg().trim_start_matches(','));
   let answer = call(Surface::Composer.name(), ComposerOp::GetDraft.name(), &args).ok()?;
   parse_draft(&answer)
}

fn replace_range(start: usize, end: usize, text: &str) -> bool {
   let args = format!(
      "{{\"start\":{start},\"end\":{end},\"text\":{}{}}}",
      quote(text),
      field_arg()
   );
   call(Surface::Composer.name(), ComposerOp::ReplaceRange.name(), &args).is_ok()
}

/// Shows the chips (`[{text, kind, hint}]` JSON) over the box at `place`, or
/// with `None` hides them.
fn set_strip(chips: Option<&str>, place: &str, anchor: &str) {
   let args = format!(
      "{{\"chips\":{},\"place\":\"{place}\",\"anchor\":{}{}}}",
      chips.unwrap_or("null"),
      quote(anchor),
      field_arg()
   );
   let _ = call(Surface::Composer.name(), ComposerOp::SetStrip.name(), &args);
}

/// Leaves the original's fading bar under `text`, which a fix just put at
/// `start`.
fn set_mark(start: usize, text: &str) {
   // Only the message box's letters are known well enough to draw under.
   if FIELD.with_borrow(Option::is_some) {
      return;
   }
   let args = format!("{{\"start\":{start},\"text\":{}}}", quote(text));
   let _ = call(Surface::Composer.name(), ComposerOp::SetMark.name(), &args);
}

fn set_menu(title: &str, items: &[String]) {
   let items = items.iter().map(|item| quote(item)).collect::<Vec<_>>().join(",");
   let args = format!("{{\"title\":{},\"items\":[{items}]{}}}", quote(title), field_arg());
   let _ = call(Surface::Composer.name(), ComposerOp::SetPopup.name(), &args);
}

/// The caret's line up to the middle of the word in `range` (UTF-16), which
/// the strip sits over.
fn anchor(text: &str, range: (usize, usize)) -> Option<String> {
   let (start, end) = (byte_at(text, range.0)?, byte_at(text, range.1)?);
   let word = text.get(start..end)?;
   let line_start = text[..start].rfind('\n').map_or(0, |at| at + 1);
   let half: String = word.chars().take(word.chars().count().div_ceil(2)).collect();
   Some(format!("{}{half}", &text[line_start..start]))
}

/// The word around a collapsed caret, and the text on its line either side.
fn at_caret(draft: &Draft) -> Option<AtCaret> {
   let (start, end) = draft.selection;
   if start != end {
      return None;
   }
   let caret = byte_at(&draft.text, end)?;
   let text = &draft.text;
   let word_start = text[..caret]
      .char_indices()
      .rev()
      .take_while(|(_, c)| is_word_char(*c))
      .last()
      .map_or(caret, |(at, _)| at);
   let word_end = text[caret..]
      .char_indices()
      .find(|(_, c)| !is_word_char(*c))
      .map_or(text.len(), |(at, _)| caret + at);
   let line_start = text[..word_start].rfind('\n').map_or(0, |at| at + 1);
   let line_end = text[word_end..].find('\n').map_or(text.len(), |at| word_end + at);
   Some(AtCaret {
      word:   text[word_start..word_end].to_owned(),
      start:  word_start,
      all:    text[..caret].to_owned(),
      before: text[line_start..word_start].to_owned(),
      after:  text[word_end..line_end].to_owned(),
   })
}

/// Code, commands, mentions, emoji, links and file names, judged by the
/// draft before the caret and the text touching the word.
fn blocked_by_context(all: &str, before: &str, word: &str, after: &str) -> bool {
   if all.trim_start().starts_with('/') {
      return true;
   }
   if all.matches("```").count() % 2 == 1 {
      return true;
   }
   let mut outside = String::new();
   let mut rest = all;
   while let Some(open) = rest.find("```") {
      outside.push_str(&rest[..open]);
      match rest[open + 3..].find("```") {
         Some(close) => rest = &rest[open + 3 + close + 3..],
         None => {
            rest = "";
         },
      }
   }
   outside.push_str(rest);
   if outside.matches('`').count() % 2 == 1 {
      return true;
   }

   let touching_before = before.rsplit(char::is_whitespace).next().unwrap_or("");
   let touching_after = after.split(char::is_whitespace).next().unwrap_or("");
   let near = |text: &str| text.chars().any(|c| c.is_ascii_digit() || BLOCKED_NEAR.contains(c));
   if near(touching_before) || near(touching_after) {
      return true;
   }
   let mut tail = touching_after.chars();
   if tail.next() == Some('.') && tail.next().is_some_and(char::is_alphabetic) {
      return true;
   }
   let mut head = touching_before.chars().rev();
   if head.next() == Some('.') && head.next().is_some_and(char::is_alphabetic) {
      return true;
   }
   let chunk = format!("{touching_before}{word}{touching_after}").to_lowercase();
   chunk.contains("http:") || chunk.contains("https:") || chunk.contains("www.")
}

/// The word before in the same sentence, and whether a sentence starts here.
fn context(before: &str) -> (Option<String>, bool) {
   let trimmed = before.trim_end();
   let line_start = before.trim_end_matches([' ', '\t']).ends_with('\n');
   let sentence_start = trimmed.is_empty() || trimmed.ends_with(['.', '!', '?']) || line_start;
   if sentence_start {
      return (None, true);
   }
   let rest = before.trim_end_matches([' ', '\t', ',']);
   let start = rest
      .char_indices()
      .rev()
      .take_while(|(_, c)| c.is_alphabetic() || matches!(c, '\'' | '\u{2019}'))
      .last()
      .map(|(at, _)| at);
   (start.map(|start| rest[start..].to_owned()), false)
}

/// Mostly unknown words: another language, where fixes would do harm.
fn looks_foreign(engine: &Engine, all: &str) -> bool {
   let words: Vec<&str> = all
      .split(|c: char| !(c.is_alphabetic() || matches!(c, '\'' | '\u{2019}')))
      .filter(|word| !word.is_empty())
      .collect();
   let Some((_, words)) = words.split_last() else {
      return false;
   };
   if words.len() < 6 {
      return false;
   }
   let unknown = words.iter().filter(|word| !engine.is_known(word)).count();
   unknown * 5 > words.len() * 3
}

/// A capitalized word kept as typed is learned lowercase, so "Teh" doesn't
/// add a capital-only word.
fn learned_form(word: &str) -> String {
   let mut chars = word.chars();
   let capitalized = chars.next().is_some_and(char::is_uppercase)
      && chars.all(|c| c.is_lowercase() || matches!(c, '\'' | '\u{2019}'));
   if capitalized { word.to_lowercase() } else { word.to_owned() }
}

impl State {
   /// The undo of the last fix, while the caret sits right after it and the
   /// text is unchanged; otherwise forgets it.
   fn current_fix(&mut self, draft: &Draft, at: &AtCaret) -> Option<&LastFix> {
      let valid = self.last_fix.as_ref().is_some_and(|fix| {
         let done = format!("{}{}", fix.fixed, fix.sep);
         let caret = draft.selection.1;
         at.word.is_empty()
            && caret == fix.start + utf16_len(&done)
            && byte_at(&draft.text, fix.start).is_some_and(|from| draft.text[from..].starts_with(&done))
      });
      if !valid {
         self.last_fix = None;
      }
      self.last_fix.as_ref()
   }

   fn view(&mut self, draft: &Draft) -> Option<View> {
      let options = &self.options;
      if options.mode == Mode::Off || (draft.editing && !options.edit_messages) {
         return None;
      }
      let at = at_caret(draft)?;
      if at.all.trim().is_empty() && at.word.is_empty() && at.after.is_empty() {
         let own = kept_in();
         self.kept.retain(|key| !key.starts_with(&own));
         self.last_fix = None;
         self.auto_space = None;
      }
      let start = utf16_len(&draft.text[..at.start]);
      let end = start + utf16_len(&at.word);

      if let Some(fix) = self.current_fix(draft, &at) {
         return Some(View {
            slots:      vec![Slot {
               kind:   SlotKind::Undo,
               insert: fix.original.clone(),
            }],
            primary:    0,
            word:       String::new(),
            start,
            end,
            line_ended: at.after.is_empty(),
            key:        format!("undo:{}", fix.start),
         });
      }

      let options = &self.options;
      let engine = &self.engine;
      let (prev, sentence_start) = context(&draft.text[..at.start]);
      let key = format!("{start}:{}", at.word);
      if self.dismissed.as_deref() == Some(key.as_str()) {
         return None;
      }
      self.dismissed = None;
      let view = |slots: Vec<Slot>, primary: usize| View {
         slots,
         primary,
         word: at.word.clone(),
         start,
         end,
         line_ended: at.after.is_empty(),
         key: key.clone(),
      };

      if at.word.is_empty() {
         let prev = prev.as_deref()?;
         if !options.next_word
            || !engine.is_known(prev)
            || !at.before.ends_with(char::is_whitespace)
            || !(at.after.is_empty() || at.after.starts_with(char::is_whitespace))
            || blocked_by_context(&at.all, at.before.trim_end(), "", &at.after)
         {
            return None;
         }
         let mut slots: Vec<Slot> = engine
            .predict(Some(prev), 3)
            .into_iter()
            .map(|word| Slot {
               kind:   SlotKind::Prediction,
               insert: word,
            })
            .collect();
         if slots.is_empty() {
            return None;
         }
         let primary = if slots.len() == 3 {
            slots.swap(0, 1);
            1
         } else {
            0
         };
         return Some(view(slots, primary));
      }

      if blocked_by_context(&at.all, &at.before, &at.word, &at.after) || draft.selection.1 != end {
         return None;
      }
      let sensitivity = (options.mode == Mode::Auto).then_some(options.sensitivity);
      let result = engine.suggest(
         &at.word,
         prev.as_deref(),
         3,
         sensitivity,
         options.capitalize && sentence_start,
      );
      if result.skip {
         return None;
      }
      let literal = Slot {
         kind:   SlotKind::Literal,
         insert: at.word.clone(),
      };
      let fix_allowed = options.mode == Mode::Auto && !self.kept.contains(&(kept_in() + &key)) && !looks_foreign(engine, &at.all);

      if let Some(fixed) = result.auto_correct.filter(|_| fix_allowed) {
         let lower = fixed.to_lowercase();
         let alt = result
            .candidates
            .iter()
            .find(|candidate| candidate.word.to_lowercase() != lower)
            .map(|candidate| candidate.word.clone());
         let mut slots = vec![literal, Slot {
            kind:   SlotKind::Fix,
            insert: fixed,
         }];
         if let Some(alt) = alt {
            slots.push(Slot {
               kind:   SlotKind::Suggestion,
               insert: alt,
            });
         }
         return Some(view(slots, 1));
      }
      if result.candidates.is_empty() {
         return None;
      }
      if !result.known {
         let mut slots = vec![literal];
         slots.extend(result.candidates.iter().take(2).map(|candidate| Slot {
            kind:   SlotKind::Suggestion,
            insert: candidate.word.clone(),
         }));
         return Some(view(slots, 1));
      }

      let typed_lower = at.word.to_lowercase();
      let mut completions = result
         .candidates
         .iter()
         .filter(|candidate| candidate.kind == Found::Completion && candidate.word.to_lowercase().starts_with(&typed_lower))
         .map(|candidate| Slot {
            kind:   SlotKind::Suggestion,
            insert: candidate.word.clone(),
         });
      let first = completions.next()?;
      let second = completions.next();
      let mut slots = vec![first, Slot {
         kind:   SlotKind::Typed,
         insert: at.word.clone(),
      }];
      slots.extend(second);
      Some(view(slots, 1))
   }

   /// The strip's chips as `set-strip` JSON: kept words in quotes, the
   /// highlighted one marked, and the key that takes it on that chip.
   fn strip(&self, view: &View) -> String {
      let chips: Vec<String> = view
         .slots
         .iter()
         .enumerate()
         .map(|(i, slot)| {
            let label = match slot.kind {
               SlotKind::Literal => format!("\u{201c}{}\u{201d}", slot.insert),
               SlotKind::Undo => format!("\u{21b6} \u{201c}{}\u{201d}", slot.insert),
               _ => slot.insert.clone(),
            };
            let kind = match slot.kind {
               SlotKind::Literal => "literal",
               SlotKind::Undo => "undo",
               SlotKind::Fix if i == view.primary => "fix",
               _ if i == view.primary => "primary",
               _ => "plain",
            };
            let hint = match slot.kind {
               _ if !self.options.key_hints || i != view.primary => None,
               // The word as typed needs no key.
               SlotKind::Typed => None,
               SlotKind::Fix => Some("Space"),
               SlotKind::Undo => Some("Backspace"),
               _ if self.mac => Some("\u{2303} Enter"),
               _ => Some("Ctrl Space"),
            }
            .map_or_else(|| "null".to_owned(), quote);
            let tooltip = format!(
               "{} \u{201c}{}\u{201d} ({}{})",
               if slot.kind == SlotKind::Undo { "Undo, keep" } else { "Use" },
               slot.insert,
               if self.mac { "\u{2303}" } else { "Alt+" },
               i + 1
            );
            format!(
               "{{\"text\":{},\"kind\":\"{kind}\",\"hint\":{hint},\"tooltip\":{}}}",
               quote(&label),
               quote(&tooltip)
            )
         })
         .collect();
      format!("[{}]", chips.join(","))
   }

   /// Goes over to the box `draft` is in, leaving what belongs to another.
   /// `false` for a box that lost the focus, after its strip is gone.
   fn enter(&mut self, draft: &Draft) -> bool {
      let gone = draft.field.as_ref().is_some_and(|(_, focused)| !focused);
      let id = draft.field.as_ref().map(|(id, _)| id.clone());
      let before = FIELD.with_borrow(Clone::clone);
      if gone && before != id {
         return false;
      }
      if gone || before != id {
         self.close_menu();
         if self.strip_on {
            self.strip_on = false;
            set_strip(None, self.options.place, "");
         }
         self.last_fix = None;
         self.auto_space = None;
         self.dismissed = None;
         FIELD.set(id.filter(|_| !gone));
      }
      !gone
   }

   /// Shows the strip for `draft`, or hides it.
   fn refresh(&mut self, draft: &Draft) {
      let view = self.view(draft);
      let chips = view.as_ref().map(|view| self.strip(view));
      if chips.is_none() && !self.strip_on {
         return;
      }
      self.strip_on = chips.is_some();
      // Over the word a fix just put in, while it can be undone.
      let range = match (&self.last_fix, &view) {
         (Some(fix), _) => (fix.start, fix.start + utf16_len(&fix.fixed)),
         (None, Some(view)) => (view.start, view.end),
         (None, None) => (0, 0),
      };
      let anchor = anchor(&draft.text, range).unwrap_or_default();
      set_strip(chips.as_deref(), self.options.place, &anchor);
   }

   /// Closes the right-click menu, as the original's closes on any other
   /// click or key.
   fn close_menu(&mut self) {
      if !self.menu.is_empty() {
         self.menu.clear();
         set_menu("", &[]);
      }
   }

   /// A strip chip pressed: picks it, or with the right button opens the
   /// original's menu to keep or block its word.
   fn chip(&mut self, draft: &Draft, index: usize, right: bool) {
      self.close_menu();
      let Some(view) = self.view(draft) else {
         return;
      };
      let Some(slot) = view.slots.get(index) else {
         return;
      };
      if !right {
         if self.apply(draft, &view, index) {
            self.last_fix = None;
         }
         return;
      }
      let word = slot.insert.clone();
      let stored = learned_form(&word);
      let mut items = Vec::new();
      self.menu.clear();
      let keeps = matches!(slot.kind, SlotKind::Literal | SlotKind::Undo);
      if keeps && !self.engine.is_known(&word) && !self.engine.is_known(&stored) {
         items.push(format!("Add \u{201c}{stored}\u{201d} to dictionary"));
         self.menu.push(MenuAction::Add(stored));
      }
      if matches!(slot.kind, SlotKind::Fix | SlotKind::Suggestion | SlotKind::Prediction) {
         items.push(format!("Never suggest \u{201c}{word}\u{201d}"));
         self.menu.push(MenuAction::Block(word.clone()));
      }
      items.push("Autocorrect settings".to_owned());
      self.menu.push(MenuAction::Settings);
      set_menu("Autocorrect", &items);
   }

   /// A row of the right-click menu picked. True for the one that opens the
   /// settings.
   fn menu_pick(&mut self, index: usize) -> bool {
      let actions = std::mem::take(&mut self.menu);
      match actions.into_iter().nth(index) {
         Some(MenuAction::Add(word)) => self.add_word(word),
         Some(MenuAction::Block(word)) => {
            let word = engine::normalize(&word);
            if !self.blocked.iter().any(|held| engine::normalize(held) == word) {
               self.blocked.push(word);
               self.save_lists(false, true);
               self.apply_words();
            }
         },
         Some(MenuAction::Settings) => return true,
         None => {},
      }
      false
   }

   fn count_fix(&mut self) {
      self.fixed += 1;
      save_fixed(self.fixed);
   }

   fn add_word(&mut self, word: String) {
      self.add_words([word]);
   }

   /// Saves the words or the never suggested ones, and what an earlier failure
   /// left unsaved. Whether everything is saved.
   fn save_lists(&mut self, words: bool, blocked: bool) -> bool {
      self.words_due |= words;
      self.blocked_due |= blocked;
      if self.words_due {
         self.words_due = !save_list(WORDS_KEY, &self.words);
      }
      if self.blocked_due {
         self.blocked_due = !save_list(BLOCKED_KEY, &self.blocked);
      }
      let saved = !self.words_due && !self.blocked_due;
      if !saved {
         toast("Couldn't save your dictionary");
      }
      saved
   }

   /// Adds `list` to the dictionary, and takes those words off the never
   /// suggested ones. How many were new, and whether everything is saved.
   fn add_words(&mut self, list: impl IntoIterator<Item = String>) -> (usize, bool) {
      let added = join(&mut self.words, list);
      if added == 0 {
         return (0, self.save_lists(false, false));
      }
      let new: HashSet<String> = self.words[self.words.len() - added..]
         .iter()
         .map(|word| engine::normalize(word))
         .collect();
      let before = self.blocked.len();
      self.blocked.retain(|word| !new.contains(&engine::normalize(word)));
      let saved = self.save_lists(true, self.blocked.len() != before);
      self.apply_words();
      self.share(self.words.len() - added);
      (added, saved)
   }

   /// Has Discord's spellcheck hear of the words from `first` on.
   fn share(&mut self, first: usize) {
      if !self.shares || !self.options.share {
         return;
      }
      self.to_share.extend_from_slice(&self.words[first..]);
      if !self.sharing && !self.to_share.is_empty() {
         self.sharing = true;
         defer(SHARE_TAG, 0);
      }
   }

   /// Takes the next words for Discord's spellcheck, without those gone from
   /// the dictionary since. None ends the sharing.
   fn next_shared(&mut self) -> Vec<String> {
      let held: HashSet<&str> = self.words.iter().map(String::as_str).collect();
      let mut batch = Vec::new();
      while batch.len() < SHARED_AT_ONCE && self.options.share && !self.to_share.is_empty() {
         let left = self.to_share.len().min(SHARED_AT_ONCE - batch.len());
         batch.extend(
            self
               .to_share
               .drain(..left)
               .filter(|word| held.contains(word.as_str()) && can_share(word)),
         );
      }
      if batch.is_empty() {
         self.sharing = false;
         self.to_share.clear();
      }
      batch
   }

   /// Notes the words Discord's spellcheck was taught.
   fn shared(&mut self, words: Vec<String>) {
      if join(&mut self.synced, words) > 0 {
         save_list(SYNCED_KEY, &self.synced);
      }
      // Those removed while they were on their way.
      let gone = self
         .synced
         .iter()
         .filter(|word| !self.words.contains(word))
         .cloned()
         .collect::<Vec<_>>();
      for word in gone {
         self.unshare(&word);
      }
   }

   /// Has Discord's spellcheck forget `word` if it only knows it from here.
   fn unshare(&mut self, word: &str) {
      let Some(at) = self.synced.iter().position(|held| held == word) else {
         return;
      };
      let word = self.synced.remove(at);
      save_list(SYNCED_KEY, &self.synced);
      if self.shares
         && self.options.share
         && !self.words.iter().any(|held| same_word(held, &word))
         && !call_words(ComposerOp::SpellUnlearn, &[word])
      {
         log_write(Level::Warn, "Discord's spellcheck keeps a removed word");
      }
   }

   fn remove_word(&mut self, word: &str) {
      self.words.retain(|held| held != word);
      self.unshare(word);
      self.save_lists(true, false);
      self.apply_words();
   }

   fn unblock(&mut self, word: &str) {
      self.blocked.retain(|held| held != word);
      self.save_lists(false, true);
      self.apply_words();
   }

   /// Feeds the dictionary and the never suggested words to the engine, and
   /// shows them on the settings page.
   fn apply_words(&mut self) {
      self.engine.set_user_words(self.words.iter().map(String::as_str));
      self.engine.set_blocked(self.blocked.iter().map(String::as_str));
      panel::update(self);
   }

   /// Shows how many typos were fixed once that changed.
   fn show_fixed(&mut self) {
      if self.fixed != self.shown_fixed {
         self.shown_fixed = self.fixed;
         panel::status(self);
      }
   }

   /// Puts `insert` in place of the view's word, with a space when nothing
   /// follows on the line.
   fn insert_slot(&mut self, view: &View, insert: &str) -> bool {
      let space = if view.line_ended { " " } else { "" };
      if !replace_range(view.start, view.end, &format!("{insert}{space}")) {
         return false;
      }
      if !space.is_empty() {
         self.auto_space = Some(view.start + utf16_len(insert) + 1);
      }
      true
   }

   fn undo_last_fix(&mut self, draft: &Draft) -> bool {
      let Some(at) = at_caret(draft) else {
         return false;
      };
      let Some(fix) = self.current_fix(draft, &at) else {
         return false;
      };
      let end = fix.start + utf16_len(&fix.fixed) + utf16_len(&fix.sep);
      if !replace_range(fix.start, end, &format!("{}{}", fix.original, fix.sep)) {
         return false;
      }
      let Some(fix) = self.last_fix.take() else {
         return false;
      };
      self.fixed = self.fixed.saturating_sub(1);
      save_fixed(self.fixed);
      let keep = self.engine.note_revert(&fix.original, &fix.fixed);
      save_reverts(&self.engine);
      if keep {
         self.add_word(learned_form(&fix.original));
      }
      self.kept.insert(format!("{}{}:{}", kept_in(), fix.start, fix.original));
      true
   }

   fn apply(&mut self, draft: &Draft, view: &View, index: usize) -> bool {
      let Some(slot) = view.slots.get(index) else {
         return false;
      };
      match slot.kind {
         SlotKind::Undo => self.undo_last_fix(draft),
         SlotKind::Prediction => self.insert_slot(view, &slot.insert),
         kind => {
            if kind == SlotKind::Literal {
               let best = &view.slots[view.primary];
               if best.kind != SlotKind::Literal {
                  let keep = self.engine.note_revert(&view.word, &best.insert);
                  save_reverts(&self.engine);
                  if keep {
                     self.add_word(learned_form(&view.word));
                  }
               }
               self.kept.insert(kept_in() + &view.key);
            }
            let typo = kind == SlotKind::Fix || (kind == SlotKind::Suggestion && !self.engine.is_known(&view.word));
            let done = self.insert_slot(view, &slot.insert);
            if done && typo {
               self.count_fix();
            }
            done
         },
      }
   }

   fn pick(&mut self, draft: &Draft, index: Option<usize>) -> bool {
      let Some(view) = self.view(draft) else {
         return false;
      };
      // Tab and the accept shortcut never undo a fix; Backspace, Ctrl+Z and the number do.
      if index.is_none() && view.slots[view.primary].kind == SlotKind::Undo {
         return false;
      }
      self.apply(draft, &view, index.unwrap_or(view.primary))
   }

   /// Fixes the word at the caret as `sep` ends it.
   fn auto_fix(&mut self, draft: &Draft, sep: &str) -> bool {
      let Some(view) = self.view(draft) else {
         return false;
      };
      let fix = &view.slots[view.primary];
      if fix.kind != SlotKind::Fix || view.word.is_empty() {
         return false;
      }
      // "well," and "were." are almost never "we'll," or "we're.", so
      // contractions of real words only happen on space.
      if sep != " " && fix.insert.contains(['\'', '\u{2019}']) && self.engine.is_known(&view.word) {
         return false;
      }
      if !replace_range(view.start, view.end, &format!("{}{sep}", fix.insert)) {
         return false;
      }
      self.last_fix = Some(LastFix {
         start:    view.start,
         original: view.word.clone(),
         fixed:    fix.insert.clone(),
         sep:      sep.to_owned(),
      });
      set_mark(view.start, &fix.insert);
      self.count_fix();
      true
   }

   /// After a picked slot's own space, punctuation takes its place.
   fn swallow_space(&mut self, draft: &Draft, typed: &str, space: Option<usize>) -> bool {
      let Some(space) = space else {
         return false;
      };
      if !SWALLOW.contains(&typed) || draft.selection != (space, space) {
         return false;
      }
      let Some(at) = at_caret(draft) else {
         return false;
      };
      at.word.is_empty() && at.all.ends_with(' ') && replace_range(space - 1, space, typed)
   }

   /// Handles a key in the message box; true swallows it.
   fn key(&mut self, key: &KeyPress, draft: &Draft) -> bool {
      if self.options.mode == Mode::Off || (draft.editing && !self.options.edit_messages) {
         return false;
      }
      self.close_menu();
      let mods = key.ctrl || key.alt || key.meta;
      let space = self.auto_space.take();

      let undo = (key.name == "backspace" && !mods && !key.shift)
         || (key.name.eq_ignore_ascii_case("z")
            && (key.ctrl, key.meta) == (!self.mac, self.mac)
            && !key.alt
            && !key.shift);
      if undo && self.last_fix.is_some() {
         if self.undo_last_fix(draft) {
            return true;
         }
         self.last_fix = None;
         return false;
      }

      let only = |ctrl: bool, alt: bool| key.ctrl == ctrl && key.alt == alt && !key.meta && !key.shift;
      let accept = if (key.name == "space" || self.mac && key.name == "enter") && only(true, false) {
         Some(None)
      } else if let Some(digit @ '1'..='3') = key.name.chars().next().filter(|_| key.name.len() == 1)
         && only(self.mac, !self.mac)
      {
         Some(Some(digit as usize - '1' as usize))
      } else if key.name == "tab" && only(false, false) && self.options.tab_accepts {
         Some(None)
      } else {
         None
      };
      if let Some(index) = accept {
         let done = self.pick(draft, index);
         if index.is_some() || done {
            self.last_fix = None;
         }
         return done;
      }

      self.last_fix = None;
      let typed = key.typed();
      if !mods && self.swallow_space(draft, typed, space) {
         return true;
      }
      if key.name == "escape" && !mods {
         // Other boxes mostly sit in windows Escape would close, so the first one
         // only hides what shows, be it suggestions or the way back from a fix.
         let hides = draft.field.is_some() && self.strip_on;
         let view = self.view(draft);
         if view.is_some() || hides {
            self.dismissed = view.map(|view| view.key);
            self.refresh(draft);
         }
         return hides;
      }
      if key.name == "enter" && !key.shift {
         // Only the message box sends on Enter.
         if draft.field.is_none() {
            self.kept.retain(|key| !key.starts_with('/'));
         }
         return false;
      }
      !mods && BOUNDARY.contains(&typed) && self.options.mode == Mode::Auto && self.auto_fix(draft, typed)
   }
}

struct KeyPress {
   name:  String,
   text:  Option<String>,
   ctrl:  bool,
   shift: bool,
   alt:   bool,
   meta:  bool,
}

impl KeyPress {
   fn parse(payload: &str) -> Option<Self> {
      let key = Json::parse(payload)?;
      let flag = |name: &str| key.get(name).and_then(|flag| flag.boolean()).unwrap_or(false);
      Some(Self {
         name:  key.get("key")?.text()?,
         text:  key.get("text").and_then(|text| text.text()),
         ctrl:  flag("ctrl"),
         shift: flag("shift"),
         alt:   flag("alt"),
         meta:  flag("meta"),
      })
   }

   /// The character the key types, as the original's `KeyboardEvent.key`.
   fn typed(&self) -> &str {
      match self.text.as_deref() {
         Some(text) if !text.is_empty() => text,
         _ if self.name == "space" => " ",
         _ => self.name.as_str(),
      }
   }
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

/// Learns known words only, so a typo sent again and again never turns into
/// a "real" word; words to keep reach the dictionary by undoing a fix twice.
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

/// The message box menu's rows, by the spelling ones where those are.
fn mode_rows(mode: Mode) -> String {
   let rows = MODES
      .map(|(id, label, value)| {
         format!(
            r#"{{"id":"vc-autocorrect-{id}","label":"{label}","checked":{}}}"#,
            value == mode
         )
      })
      .join(",");
   format!(
      r#"[{{"id":"vc-autocorrect","label":"Autocorrect","group":["spellcheck","add-to-dictionary"],"apart":true,"children":[{rows}]}}]"#
   )
}

/// Has the composer events tell of the other boxes people write in too.
const EVERY_BOX: &str = r#"{"fields":"all"}"#;

/// What the words kept as typed in the box being written in are filed under.
fn kept_in() -> String {
   FIELD.with_borrow(|field| format!("{}/", field.as_deref().unwrap_or_default()))
}

struct Autocorrect;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [surfaces, messages, files, plugins, gateway, http, database],
   description: "Phone style autocorrect for the chat box and every other box you write in, like your custom status and About Me. Suggestions show above what you type, typos get fixed when you press space, and Backspace undoes a fix.",
   version: "2.1.4",
   min_sunbird: "2026.12.25.1200",
   author: "Cindercord",
)]
impl Plugin for Autocorrect {
   async fn init() -> Result<(), String> {
      let fixed = storage::get(FIXED_KEY).and_then(|saved| saved.trim().parse().ok()).unwrap_or(0);
      let (words, blocked) = load_words();
      let composer = Surface::Composer.name();
      let mut listeners = vec![
         listen(DRAFT_TAG, composer, ComposerKind::DraftChanged.name(), EVERY_BOX),
         listen(KEY_TAG, composer, ComposerKind::Key.name(), EVERY_BOX),
         listen(POPUP_TAG, composer, ComposerKind::Popup.name(), "null"),
      ]
      .into_iter()
      .collect::<Result<Vec<_>, _>>()
      .map_err(|err| format!("{}: needs the composer surface", err.name()))?;
      for kind in [MenusKind::Rows, MenusKind::Pressed] {
         match listen(MENU_TAG, Surface::Menus.name(), kind.name(), r#"{"target":"textarea"}"#) {
            Ok(listener) => listeners.push(listener),
            Err(err) => {
               log_write(Level::Info, &format!("no message box menu: {}", err.name()));
               break;
            },
         }
      }

      let shares = match listen(SPELL_TAG, composer, ComposerKind::SpellChanged.name(), "null") {
         Ok(listener) => {
            listeners.push(listener);
            true
         },
         Err(_) => false,
      };
      define_settings(shares);

      let mut engine = Engine::new(is_laugh);
      load_learned(&mut engine);
      load_reverts(&mut engine);
      let mut state = State {
         engine,
         words,
         blocked,
         words_due: false,
         blocked_due: false,
         shares,
         synced: saved_list(SYNCED_KEY),
         to_share: Vec::new(),
         sharing: false,
         lists_failed: false,
         loading: false,
         names_from: None,
         options: read_options(),
         mac: running_on() == Platform::Macos,
         unsaved: 0,
         fixed,
         shown_fixed: fixed,
         last_fix: None,
         auto_space: None,
         kept: HashSet::new(),
         dismissed: None,
         strip_on: false,
         menu: Vec::new(),
         _hook: hook_send(SEND_TAG),
         _listeners: listeners,
      };
      panel::open(&state);
      state.apply_words();
      state.share(0);
      STATE.set(Some(state));
      defer(LISTS_TAG, 0);
      Ok(())
   }

   async fn deferred(tag: u32, _id: u64) {
      match tag {
         LISTS_TAG => load_lists().await,
         SHARE_TAG => share_words().await,
         _ => {},
      }
   }

   fn leaving() {
      with_state(|state| {
         if state.unsaved > 0 {
            state.unsaved = 0;
            save_learned(&state.engine);
         }
         if state.words_due || state.blocked_due {
            state.save_lists(false, false);
         }
      });
   }

   async fn setting_changed(key: String, _value: Value) {
      let draft = current_draft();
      STATE.with_borrow_mut(|state| {
         let Some(state) = state.as_mut() else {
            return;
         };
         state.options = read_options();
         if key == SHARE {
            state.share(0);
         }
         if let Some(draft) = draft {
            state.refresh(&draft);
         }
      });
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      let ask = match event {
         Event::Press => panel::pressed(tag),
         Event::Submit(_) => panel::submitted(tag),
         Event::Input(typed) => {
            with_state(|state| panel::typed(tag, typed, state));
            return;
         },
         _ => return,
      };
      match ask {
         Ask::Add(typed) => {
            let words = typed
               .split(|c: char| c.is_whitespace() || c == ',')
               .filter(|word| !word.is_empty())
               .map(str::to_owned);
            with_state(|state| state.add_words(words));
            return;
         },
         Ask::Remove(word) => {
            with_state(|state| state.remove_word(&word));
            return;
         },
         Ask::Unblock(word) => {
            with_state(|state| state.unblock(&word));
            return;
         },
         Ask::Retry => return load_lists().await,
         Ask::Import => return import_words().await,
         Ask::Export => return export_words().await,
         Ask::Nothing => return,
         Ask::Forget => {},
      }
      let picked = choose(
         Some("Forget learned typing?".to_owned()),
         Some(
            "Autocorrect forgets which words you use most and which words you put together. Your dictionary stays."
               .to_owned(),
         ),
         vec![
            DialogChoice {
               label:  "Forget".to_owned(),
               icon:   None,
               danger: true,
            },
            DialogChoice {
               label:  "Cancel".to_owned(),
               icon:   None,
               danger: false,
            },
         ],
      )
      .await;
      if picked != Some(0) {
         return;
      }
      STATE.with_borrow_mut(|state| {
         if let Some(state) = state.as_mut() {
            state.engine.forget();
            state.unsaved = 0;
         }
      });
      storage::delete(LEARNED_KEY);
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      if tag == MENU_TAG {
         let mode = Json::parse(&payload)
            .and_then(|pressed| pressed.get("child")?.text())
            .and_then(|child| child.strip_prefix("vc-autocorrect-").map(str::to_owned));
         if let Some(mode) = mode
            && !settings::set(MODE, &Value::Text(mode))
         {
            log_write(Level::Warn, "The mode could not be saved");
         }
         return;
      }
      if tag == SPELL_TAG {
         let Some(done) = Json::parse(&payload) else {
            return;
         };
         let flag = |key: &str| done.get(key).and_then(|flag| flag.boolean());
         if flag("forgot") == Some(true) {
            return;
         }
         let words = done
            .get("words")
            .map(|words| words.items().iter().filter_map(Json::text).collect())
            .unwrap_or_default();
         let running = flag("running") == Some(true);
         with_state(|state| {
            state.shared(words);
            if !running {
               state.sharing = false;
               state.to_share.clear();
            }
         });
         if running {
            sleep(BETWEEN_SHARES).await;
            share_words().await;
         }
         return;
      }
      if tag == POPUP_TAG {
         let Some(event) = Json::parse(&payload) else {
            return;
         };
         let action = event.get("action").and_then(|action| action.text()).unwrap_or_default();
         let index = event.get("index").and_then(|n| n.unsigned()).and_then(|n| usize::try_from(n).ok());
         let draft = current_draft();
         let settings = STATE.with_borrow_mut(|state| {
            let Some(state) = state.as_mut() else {
               return false;
            };
            match (action.as_str(), index) {
               ("pick", Some(index)) => return state.menu_pick(index),
               ("dismiss", _) => state.menu.clear(),
               (pressed @ ("chip" | "context"), Some(index)) => {
                  let right = pressed == "context";
                  if let Some(draft) = &draft {
                     state.chip(draft, index, right);
                  }
               },
               _ => {},
            }
            false
         });
         if settings {
            show_settings();
         }
         return;
      }
      if tag != DRAFT_TAG {
         return;
      }
      let Some(draft) = parse_draft(&payload) else {
         return;
      };
      let writing = with_state(|state| {
         let writing = state.enter(&draft);
         if writing {
            state.refresh(&draft);
         }
         state.show_fixed();
         writing
      });
      if writing != Some(true) {
         return;
      }
      if !draft.text.is_empty()
         && refresh_names().await
         && let Some(draft) = current_draft()
      {
         with_state(|state| state.refresh(&draft));
      }
   }

   fn surface_filter(tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag == MENU_TAG {
         return with_state(|state| mode_rows(state.options.mode));
      }
      if tag != KEY_TAG {
         return None;
      }
      let key = KeyPress::parse(&payload)?;
      if matches!(key.name.as_str(), "shift" | "control" | "alt" | "platform" | "function") {
         return None;
      }
      let field = Json::parse(&payload)?.get("field").and_then(|field| field.get("id")?.text());
      if field != FIELD.with_borrow(Clone::clone) {
         // Its draft is on the way and tells of it first.
         let args = format!("{{\"field\":{}}}", field.as_ref().map_or_else(|| "null".to_owned(), |id| quote(id)));
         let answer = call(Surface::Composer.name(), ComposerOp::GetDraft.name(), &args).ok()?;
         let draft = parse_draft(&answer)?;
         with_state(|state| state.enter(&draft));
      }
      let draft = current_draft()?;
      let handled = STATE.with_borrow_mut(|state| state.as_mut().is_some_and(|state| state.key(&key, &draft)));
      handled.then(|| "{\"handled\":true}".to_owned())
   }

   fn send(_tag: u32, text: String, _place: Place) -> Verdict {
      with_state(|state| {
         state.kept.retain(|key| !key.starts_with('/'));
         state.last_fix = None;
         state.auto_space = None;
         state.dismissed = None;
         if state.options.learn && state.options.mode != Mode::Off && !text.starts_with('/') {
            learn(&mut state.engine, &text);
            state.unsaved += 1;
            if state.unsaved >= SAVE_EVERY {
               state.unsaved = 0;
               save_learned(&state.engine);
            }
         }
      });
      Verdict::Keep
   }
}
