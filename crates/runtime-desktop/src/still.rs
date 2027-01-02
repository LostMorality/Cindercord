//! Whether things keep still: Discord's Reduced Motion, or the computer's while
//! it follows that.

use std::{
   sync::{
      Mutex,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

/// Whether motion is reduced. It is in a file, so only the first call waits for
/// it. It is read again now and then on a thread.
pub fn is() -> bool {
   const FRESH: Duration = Duration::from_secs(2);
   static STILL: AtomicBool = AtomicBool::new(false);
   static READ: Mutex<Option<Instant>> = Mutex::new(None);
   let mut read = READ.lock().unwrap_or_else(PoisonError::into_inner);
   let last = *read;
   if last.is_none_or(|last| last.elapsed() >= FRESH) {
      *read = Some(Instant::now());
      let look = || STILL.store(read_now(), Ordering::Release);
      if last.is_none() {
         look();
      } else {
         crate::modal::page_work(look);
      }
   }
   drop(read);
   STILL.load(Ordering::Acquire)
}

/// [`is`], read from the files now.
pub fn read_now() -> bool {
   let switch = phoenix_runtime::state().and_then(|state| {
      let files = state.files_dir();
      let user = phoenix_runtime::store::front_account(&files).and_then(|id| id.parse().ok());
      phoenix_runtime::store::reduced_motion(&files, user)
   });
   switch.unwrap_or_else(|| !crate::backdrop::moves())
}
