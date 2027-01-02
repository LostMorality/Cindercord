//! Teaches Discord's spellcheck words and has it forget them, for the
//! `composer` surface's `spell-learn` and `spell-unlearn`.
//!
//! Both go through what the message box's own menu runs, so the words end up
//! in Discord's settings and in the running spellcheck at once.

use std::{
   ffi::c_void,
   mem::MaybeUninit,
   ptr,
   sync::OnceLock,
};

use phoenix_runtime::SurfaceError;
use phoenix_sigs::locate::spell_words::{
   LEARN,
   NONE,
   SIZE,
   STATE,
   SpellWords,
   TO_LEARN,
   TO_UNLEARN,
   UNCHECKED,
   UNLEARN,
   spell_words,
};

use crate::{
   gpui::shared_str,
   headers::SmolStr,
};

/// `(out, self, misspelled: Option<&str>, suggestions: &[String],
/// text: Option<&str>, cx)`.
type MenuFn = unsafe extern "C" fn(
   *mut Menu,
   *const u8,
   *const u8,
   usize,
   *const u8,
   usize,
   *const u8,
   usize,
   *mut c_void,
) -> *mut Menu;
/// `(self, action, index, &menu, window, cx)`.
type ActFn =
   unsafe extern "C" fn(*const u8, usize, usize, *const Menu, *mut c_void, *mut c_void);

/// Every word saves Discord's settings, so only this many go at once.
pub const MOST: usize = 32;
/// And none is longer than this many bytes.
pub const LONGEST: usize = 200;

/// What a menu offers for a word.
#[repr(C, align(8))]
struct Menu([u8; SIZE]);

#[derive(Clone, Copy)]
struct Calls {
   menu: MenuFn,
   act:  ActFn,
}

static CALLS: OnceLock<Calls> = OnceLock::new();

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("spell_words", || spell_words(ix)) {
      Ok(SpellWords { menu, act }) => {
         // SAFETY: the locator checked both functions' arguments and what
         // they do with a menu.
         let calls = unsafe {
            Calls {
               menu: std::mem::transmute::<*const (), MenuFn>(ptr::with_exposed_provenance(menu)),
               act:  std::mem::transmute::<*const (), ActFn>(ptr::with_exposed_provenance(act)),
            }
         };
         let _ = CALLS.set(calls);
      },
      Err(err) => log::warn!("spellcheck words: {err}, plugins can't share theirs"),
   }
}

/// Whether this build's spellcheck can be taught.
pub fn hooked() -> bool {
   CALLS.get().is_some()
}

/// Teaches Discord those of `words` it doesn't know, or with `forget` has it
/// forget those it was taught. `plugin` hears which ones they were once it is
/// done, which is off this thread.
pub fn change(plugin: &str, words: Vec<String>, forget: bool) -> Result<(), SurfaceError> {
   let calls = *CALLS.get().ok_or(SurfaceError::NotFoundInThisBuild)?;
   let plugin = plugin.to_owned();
   let asked = crate::redraw::with_app(Box::new(move |app: *mut c_void| {
      let (mut changed, mut running) = (Vec::new(), true);
      for word in words {
         // SAFETY: the task's live App at the top of an update on the UI
         // thread.
         let Some(known) = (unsafe { knows(calls, &word, app) }) else {
            running = false;
            break;
         };
         if known == forget {
            let action = if forget { TO_UNLEARN } else { TO_LEARN };
            // SAFETY: as above.
            unsafe { act(calls, action, &word, app) };
            changed.push(word);
         }
      }
      crate::composer::surface::spell_changed(&plugin, forget, &changed, running);
   }));
   if asked { Ok(()) } else { Err(SurfaceError::Failed) }
}

/// Whether Discord was taught `word`, `None` while no spellcheck runs. Its
/// menu offers to forget the taught word it finds in a text.
///
/// # Safety
///
/// `app` is the live App, on its thread, at the top of an update.
unsafe fn knows(calls: Calls, word: &str, app: *mut c_void) -> Option<bool> {
   let mut menu = MaybeUninit::<Menu>::uninit();
   let nothing = ptr::without_provenance(8);
   // SAFETY: the function fills a whole menu and only borrows the word. With
   // nothing misspelled and no suggestions, the word to forget is all of it
   // that can own something, which goes back here.
   unsafe {
      (calls.menu)(
         menu.as_mut_ptr(),
         nothing,
         ptr::null(),
         0,
         nothing,
         0,
         word.as_ptr(),
         word.len(),
         app,
      );
      let menu = menu.as_ptr();
      if (*menu).0[STATE] == UNCHECKED {
         return None;
      }
      if (*menu).0[UNLEARN] == NONE {
         return Some(false);
      }
      let taught = menu.cast::<SmolStr>().byte_add(UNLEARN);
      let found = shared_str(taught.cast());
      taught.read().release();
      Some(found.is_some_and(|found| same(&found, word)))
   }
}

/// Discord keeps what it was taught in lower case.
fn same(taught: &str, word: &str) -> bool {
   taught.to_lowercase() == word.to_lowercase()
}

/// Does `action` for `word`, as picking it off the menu does.
///
/// # Safety
///
/// As [`knows`].
unsafe fn act(calls: Calls, action: usize, word: &str, app: *mut c_void) {
   let mut menu = Menu([0; SIZE]);
   menu.0[LEARN] = NONE;
   menu.0[UNLEARN] = NONE;
   let at = if action == TO_LEARN { LEARN } else { UNLEARN };
   let held = SmolStr::shared(word);
   // SAFETY: a `SmolStr` is 24 bytes, which both places have room for. The
   // function borrows the menu, reads only the word of its action there and
   // leaves the window be, so the word is still this one's to give up.
   unsafe {
      ptr::copy_nonoverlapping(
         (&raw const held).cast::<u8>(),
         menu.0.as_mut_ptr().add(at),
         size_of::<SmolStr>(),
      );
      (calls.act)(
         ptr::without_provenance(8),
         action,
         0,
         &raw const menu,
         ptr::null_mut(),
         app,
      );
   }
   held.release();
}

#[cfg(test)]
mod tests {
   use std::sync::Mutex;

   use super::*;

   static TAUGHT: Mutex<Vec<String>> = Mutex::new(Vec::new());

   unsafe extern "C" fn menu(
      out: *mut Menu,
      _: *const u8,
      misspelled: *const u8,
      _: usize,
      _: *const u8,
      suggestions: usize,
      text: *const u8,
      len: usize,
      app: *mut c_void,
   ) -> *mut Menu {
      assert!(misspelled.is_null() && suggestions == 0);
      let mut made = Menu([0; SIZE]);
      made.0[LEARN] = NONE;
      made.0[UNLEARN] = NONE;
      if app.is_null() {
         made.0[STATE] = UNCHECKED;
      }
      // SAFETY: the word and the menu lent by `knows`.
      unsafe {
         let text = str::from_utf8(std::slice::from_raw_parts(text, len)).unwrap();
         let taught = TAUGHT.lock().unwrap().clone();
         if let Some(word) = taught.iter().find(|word| text.to_lowercase().contains(*word)) {
            made.0[UNLEARN] = u8::try_from(word.len()).unwrap();
            made.0[UNLEARN + 1..=UNLEARN + word.len()].copy_from_slice(word.as_bytes());
         }
         out.write(made);
      }
      out
   }

   unsafe extern "C" fn act_on(
      _: *const u8,
      action: usize,
      _: usize,
      menu: *const Menu,
      window: *mut c_void,
      _: *mut c_void,
   ) {
      assert!(window.is_null());
      // SAFETY: the menu lent by `act`.
      let word = |at: usize| unsafe {
         let word = menu.cast::<u8>().add(at);
         (word.read() != NONE).then(|| shared_str(word.cast()).unwrap().to_lowercase())
      };
      let (learned, forgotten) = (word(LEARN), word(UNLEARN));
      match (action, learned, forgotten) {
         (TO_LEARN, Some(word), None) => TAUGHT.lock().unwrap().push(word),
         (TO_UNLEARN, None, Some(word)) => TAUGHT.lock().unwrap().retain(|held| *held != word),
         _ => unreachable!("not a menu of ours"),
      }
   }

   #[test]
   fn words_are_taught_and_forgotten_by_the_menu() {
      let calls = Calls { menu, act: act_on };
      let app = ptr::without_provenance_mut(8);
      // SAFETY: the stand-ins above take any App.
      unsafe {
         assert_eq!(knows(calls, "Blorple", app), Some(false));
         act(calls, TO_LEARN, "Blorple", app);
         assert_eq!(knows(calls, "blorple", app), Some(true));
         // A taught word inside of another is not that one.
         assert_eq!(knows(calls, "blorple's", app), Some(false));
         act(calls, TO_UNLEARN, "Blorple", app);
         assert_eq!(knows(calls, "blorple", app), Some(false));
         assert_eq!(knows(calls, "blorple", ptr::null_mut()), None);
      }
   }
}
