//! Lists the current channel among the forward picker's destinations, for
//! the `forward-to-self` tweak ([`phoenix_sigs::locate::forward_to_self`]).
//!
//! Both copies of the quick switcher search the picker runs lose their
//! current-channel filter together.

use phoenix_sigs::locate::forward_to_self;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("forward to self");

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(
      crate::located::get("forward_to_self::forward_to_self", || {
         forward_to_self::forward_to_self(ix)
      })
      .map(Vec::from),
   );
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
