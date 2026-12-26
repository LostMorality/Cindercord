//! Which profiles each logo shows on. A banner has room for a few beside
//! Discord's own buttons, and one more button holds the rest.

pub struct Fit {
   pub surfaces: &'static [&'static str],
   /// The id of the button for those that don't fit.
   pub more:     &'static str,
   pub room:     usize,
}

pub const SMALL: Fit = Fit {
   surfaces: &["popout", "sidebar"],
   more:     "more-small",
   room:     5,
};
pub const FULL: Fit = Fit {
   surfaces: &["modal"],
   more:     "more-full",
   room:     10,
};

impl Fit {
   /// How many of `count` logos show, the last place being the button's when
   /// not all fit.
   pub const fn shows(&self, count: usize) -> usize {
      if count > self.room {
         self.room - 1
      } else {
         count
      }
   }
}

/// The profiles logo `at` of `count` shows on, out of `fits`.
pub fn surfaces(fits: &[Fit], at: usize, count: usize) -> Vec<&'static str> {
   fits
      .iter()
      .filter(|fit| at < fit.shows(count))
      .flat_map(|fit| fit.surfaces)
      .copied()
      .collect()
}
