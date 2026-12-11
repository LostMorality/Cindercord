//! Polls show their vote counts and bars before you vote, for the
//! `show-poll-vote-counts` tweak ([`phoenix_sigs::locate::show_poll_vote_counts`]).
//!
//! Patches the poll flags' packing so results always show, voting stays open
//! while they do, and the footer drops its "Show results" button.

use phoenix_sigs::locate::show_poll_vote_counts;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("poll vote counts");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "show_poll_vote_counts::results_shown",
      || show_poll_vote_counts::results_shown(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
