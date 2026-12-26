//! The status last told or set, newer than Discord's cache.

pub struct Told {
   now:   Option<String>,
   /// The last one Discord told of or took, for when it refuses another.
   sure:  Option<String>,
   /// Counts what Discord told, which is newer than any try before it.
   news:  u64,
   tries: u64,
   /// The try `sure` comes from.
   took:  u64,
   /// Whether the newest try is still on its way.
   open:  bool,
}

/// A status on its way to Discord.
pub struct Try {
   status: String,
   news:   u64,
   number: u64,
}

impl Told {
   pub const fn new() -> Self {
      Self {
         now:   None,
         sure:  None,
         news:  0,
         tries: 0,
         took:  0,
         open:  false,
      }
   }

   pub fn now(&self) -> Option<String> {
      self.now.clone()
   }

   /// Discord told of `status`, or nothing is known of it any more.
   pub fn hear(&mut self, status: Option<String>) {
      self.news += 1;
      self.open = false;
      self.now.clone_from(&status);
      self.sure = status;
   }

   pub fn begin(&mut self, status: &str) -> Try {
      self.tries += 1;
      self.open = true;
      self.now = Some(status.to_owned());
      Try {
         status: status.to_owned(),
         news:   self.news,
         number: self.tries,
      }
   }

   pub fn end(&mut self, tried: Try, taken: bool) {
      if self.news != tried.news {
         return;
      }
      if self.tries == tried.number {
         self.open = false;
      }
      if taken && tried.number > self.took {
         self.took = tried.number;
         self.sure = Some(tried.status);
      }
      if !self.open {
         self.now.clone_from(&self.sure);
      }
   }
}
