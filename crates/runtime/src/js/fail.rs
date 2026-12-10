//! `phoenix.fail(message)`: a plugin reporting that it failed to start, as
//! the Equicord translator's shim does when a `start()` throws or rejects.
//!
//! Each load of a plugin gets a number, so a report from code that was
//! turned off, reloaded or removed (an old version's async start rejecting
//! after an update) is only logged and never marks the code running now.

use std::{
   collections::HashMap,
   sync::atomic::{
      AtomicU64,
      Ordering,
   },
};

use rquickjs::{
   Ctx,
   Exception,
   Function,
};

use crate::js::Registry;

/// The longest report kept, in characters; the page shows one line.
const MAX_CHARS: usize = 300;

/// What `phoenix.fail` reported, by plugin, and which load each plugin's
/// current code runs in.
#[derive(Default)]
pub struct Failures {
   reported: HashMap<String, String>,
   loads:    HashMap<String, u64>,
}

impl Failures {
   /// Starts a new load of `plugin`, forgetting its last report, and returns
   /// the load's number.
   pub fn begin(&mut self, plugin: &str) -> u64 {
      static NEXT: AtomicU64 = AtomicU64::new(1);
      let load = NEXT.fetch_add(1, Ordering::Relaxed);
      self.reported.remove(plugin);
      self.loads.insert(plugin.to_owned(), load);
      load
   }

   /// Forgets `plugin` once it is unloaded: its old code is no longer current.
   pub fn end(&mut self, plugin: &str) {
      self.reported.remove(plugin);
      self.loads.remove(plugin);
   }

   /// What `plugin` reported since its current load started.
   #[must_use]
   pub fn reported(&self, plugin: &str) -> Option<&str> {
      self.reported.get(plugin).map(String::as_str)
   }

   fn current(&self, plugin: &str, load: u64) -> bool {
      self.loads.get(plugin) == Some(&load)
   }
}

/// `message` on one line, cut to [`MAX_CHARS`].
fn one_line(message: &str) -> String {
   let flat = message.split_whitespace().collect::<Vec<_>>().join(" ");
   if flat.chars().count() <= MAX_CHARS {
      return flat;
   }
   let mut cut = flat.chars().take(MAX_CHARS - 3).collect::<String>();
   cut.push_str("...");
   cut
}

/// `phoenix.fail` for load `load` of `plugin`.
pub fn fail_function<'js>(ctx: &Ctx<'js>, plugin: &str, load: u64) -> rquickjs::Result<Function<'js>> {
   let plugin = plugin.to_owned();
   Function::new(ctx.clone(), move |ctx: Ctx<'js>, message: String| {
      let message = one_line(&message);
      let registry = ctx
         .userdata::<Registry<'js>>()
         .ok_or_else(|| Exception::throw_internal(&ctx, "no registry"))?;
      let mut failures = registry.failures.borrow_mut();
      if !failures.current(&plugin, load) {
         log::warn!(
            "[{plugin}] its old code failed after it was turned off, reloaded or removed: {message}"
         );
         return Ok(());
      }
      log::error!("[{plugin}] failed: {message}");
      failures.reported.insert(plugin.clone(), message);
      drop(failures);
      drop(registry);
      // The page redraws on its own thread: this call holds the engine.
      std::thread::spawn(crate::refresh_settings);
      Ok::<_, rquickjs::Error>(())
   })
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_report_from_an_old_load_is_not_kept() {
      let mut failures = Failures::default();
      let old = failures.begin("p");
      let new = failures.begin("p");
      assert!(failures.current("p", new));
      assert!(!failures.current("p", old));
      failures.end("p");
      assert!(!failures.current("p", new));
   }

   #[test]
   fn reports_are_one_line_and_short() {
      assert_eq!(one_line("a\n  b\tc"), "a b c");
      let long = "x".repeat(MAX_CHARS + 10);
      let cut = one_line(&long);
      assert_eq!(cut.chars().count(), MAX_CHARS);
      assert!(cut.ends_with("..."));
   }
}
