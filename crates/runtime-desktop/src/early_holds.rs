//! Holds that matter before plugins load. Discord can sign in, start its RPC
//! server and its media engine before the plugin holding one runs, so each is
//! remembered with its owner and applies from the next start's first moment,
//! until [`settle`] knows which plugins still run.

use std::{
   collections::BTreeSet,
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Mutex,
      PoisonError,
   },
};

use phoenix_runtime::atomic_file;

use crate::{
   block_krisp,
   no_rpc,
   safe_mode,
};

const FILE: &str = "early-holds.json";

#[derive(
   Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum Early {
   NoRpc,
   BlockKrisp,
}

/// A plugin and what it holds.
type Entry = (String, Early);

#[derive(Default)]
struct State {
   file:    Option<PathBuf>,
   /// What the file says.
   saved:   BTreeSet<Entry>,
   /// Remembered holds whose plugin has not taken them again yet.
   waiting: BTreeSet<Entry>,
   held:    BTreeSet<Entry>,
   /// Plugins are off this start, and what they held with them.
   idle:    bool,
   /// The start got as far as [`settle`].
   settled: bool,
}

impl State {
   /// Whether anything holds `early` right now.
   fn on(&self, early: Early) -> bool {
      let has = |entries: &BTreeSet<Entry>| entries.iter().any(|&(_, held)| held == early);
      has(&self.held) || (!self.idle && has(&self.waiting))
   }

   fn hold(&mut self, held: BTreeSet<Entry>) {
      self.waiting.retain(|entry| !held.contains(entry));
      self.held = held;
   }

   fn settle(&mut self, running: &[String]) {
      if !self.idle {
         self.waiting.retain(|(owner, _)| running.contains(owner));
      }
   }

   /// What the next start should remember, when the file says otherwise.
   fn unsaved(&self) -> Option<BTreeSet<Entry>> {
      let now = self.held.union(&self.waiting).cloned().collect();
      (now != self.saved).then_some(now)
   }

   fn apply(&mut self) {
      no_rpc::enable(self.on(Early::NoRpc));
      block_krisp::enable(self.on(Early::BlockKrisp));
      let (Some(file), Some(now)) = (&self.file, self.unsaved()) else {
         return;
      };
      let written = serde_json::to_vec(&now)
         .map_err(std::io::Error::other)
         .and_then(|bytes| atomic_file::replace(file, &bytes));
      match written {
         Ok(()) => self.saved = now,
         Err(err) => log::warn!("early holds: {}: {err}", file.display()),
      }
   }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with(change: impl FnOnce(&mut State)) {
   let mut held = STATE.lock().unwrap_or_else(PoisonError::into_inner);
   let state = held.get_or_insert_with(State::default);
   change(state);
   state.apply();
   drop(held);
}

/// Applies what the last start held, from [`crate::prepare`].
pub fn load(home: &Path) {
   let file = home.join(FILE);
   let saved = std::fs::read(&file)
      .ok()
      .and_then(|bytes| serde_json::from_slice::<BTreeSet<Entry>>(&bytes).ok())
      .unwrap_or_default();
   with(|state| {
      state.file = Some(file);
      state.waiting.clone_from(&saved);
      state.saved = saved;
      state.idle = safe_mode::expected(home);
   });
}

/// Sets every early hold taken right now.
pub fn set(held: impl IntoIterator<Item = Entry>) {
   with(|state| state.hold(held.into_iter().collect()));
}

/// Forgets what plugins that are gone or off held, once `running` started.
pub fn settle(running: &[String]) {
   with(|state| {
      state.settled = true;
      state.settle(running);
   });
}

/// Forgets what a plugin turned off or removed since held, also where this
/// build refused it the hold, so nothing else would say it let go.
pub fn plugins_changed() {
   let waits = STATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|state| state.settled && !state.idle && !state.waiting.is_empty());
   if !waits {
      return;
   }
   // Listed without the lock, which a plugin taking a hold waits for.
   let on = phoenix_runtime::plugins()
      .into_iter()
      .filter(|plugin| plugin.state.is_on())
      .map(|plugin| plugin.name)
      .collect::<Vec<_>>();
   with(|state| state.settle(&on));
}

#[cfg(test)]
mod tests {
   use super::*;

   fn entry(owner: &str, early: Early) -> Entry {
      (owner.to_owned(), early)
   }

   fn remembering(entries: &[Entry]) -> State {
      let saved = entries.iter().cloned().collect::<BTreeSet<_>>();
      State {
         waiting: saved.clone(),
         saved,
         ..State::default()
      }
   }

   #[test]
   fn a_remembered_hold_applies_until_its_plugin_is_known_to_be_off() {
      let rpc = entry("no-rpc", Early::NoRpc);
      let mut state = remembering(&[rpc.clone(), entry("gone", Early::BlockKrisp)]);
      assert!(state.on(Early::NoRpc) && state.on(Early::BlockKrisp));
      assert_eq!(state.unsaved(), None);
      state.settle(&["no-rpc".to_owned()]);
      assert!(state.on(Early::NoRpc) && !state.on(Early::BlockKrisp));
      assert_eq!(state.unsaved(), Some(BTreeSet::from([rpc])));
   }

   #[test]
   fn a_hold_this_build_refused_goes_with_its_plugin() {
      let mut state = remembering(&[entry("no-rpc", Early::NoRpc)]);
      state.settle(&["no-rpc".to_owned()]);
      // Other plugins' holds come and go.
      state.hold(BTreeSet::new());
      assert_eq!(state.unsaved(), None);
      state.settle(&["other".to_owned()]);
      assert!(!state.on(Early::NoRpc));
      assert_eq!(state.unsaved(), Some(BTreeSet::new()));
   }

   #[test]
   fn letting_go_forgets_it() {
      let rpc = entry("no-rpc", Early::NoRpc);
      let mut state = remembering(std::slice::from_ref(&rpc));
      state.hold(BTreeSet::from([rpc]));
      assert!(state.on(Early::NoRpc));
      assert_eq!(state.unsaved(), None);
      state.hold(BTreeSet::new());
      assert!(!state.on(Early::NoRpc));
      assert_eq!(state.unsaved(), Some(BTreeSet::new()));
   }

   #[test]
   fn safe_mode_keeps_it_for_the_start_after() {
      let mut state = remembering(&[entry("block-krisp", Early::BlockKrisp)]);
      state.idle = true;
      assert!(!state.on(Early::BlockKrisp));
      state.settle(&[]);
      assert_eq!(state.unsaved(), None);
   }

   #[test]
   fn the_file_reads_back() {
      let saved = BTreeSet::from([
         entry("block-krisp", Early::BlockKrisp),
         entry("no-rpc", Early::NoRpc),
      ]);
      let text = serde_json::to_string(&saved).unwrap();
      assert_eq!(text, r#"[["block-krisp","block-krisp"],["no-rpc","no-rpc"]]"#);
      assert_eq!(serde_json::from_str::<BTreeSet<Entry>>(&text).unwrap(), saved);
   }
}
