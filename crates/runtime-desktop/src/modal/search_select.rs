//! A dropdown with a text box over its options, like Discord's searchable
//! select: a settings field a plugin gives one, and `set-select-search`.

use std::{
   collections::BTreeMap,
   ffi::c_void,
   sync::{
      Arc,
      Mutex,
      PoisonError,
   },
};

use super::{
   PageFieldSpec,
   Select,
   W_FULL,
   field_block,
   force_redraw,
   forget_page_focus,
   refill_page_fields,
   scrollable,
};
use crate::gpui::{
   self,
   RawDiv,
};

/// How tall the options grow before they scroll.
const MENU_HEIGHT: f32 = 260.0;

/// What was typed over each open select, by the select's id.
static QUERIES: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// The text box over a select's options.
pub struct Search<'a> {
   /// Shown on the select while nothing is picked.
   pub placeholder: &'a str,
   pub window:      *mut c_void,
   pub app:         *mut c_void,
}

/// The places in `labels` of those `query` fits, the ones that start with it
/// first, then those a word of which does.
pub fn closest_labels<'a>(query: &str, labels: impl Iterator<Item = &'a str>) -> Vec<usize> {
   let query = query.trim().to_lowercase();
   let mut found = labels
      .enumerate()
      .filter_map(|(at, label)| {
         let label = label.to_lowercase();
         let rank = if label.starts_with(&query) {
            0
         } else if label
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word.starts_with(&query))
         {
            1
         } else if label.contains(&query) {
            2
         } else {
            return None;
         };
         Some((rank, at))
      })
      .collect::<Vec<_>>();
   if !query.is_empty() {
      found.sort_unstable();
   }
   found.into_iter().map(|(_, at)| at).collect()
}

impl Select<'_> {
   /// [`Self::push`] with a text box over the options while it is open.
   pub(super) fn push_searched(&self, mut block: RawDiv, search: &Search<'_>) -> Option<RawDiv> {
      let shown = if self.chosen.is_empty() { search.placeholder } else { self.chosen };
      let field = format!("{}-search", self.id);
      if !self.open {
         let mut queries = QUERIES.lock().unwrap_or_else(PoisonError::into_inner);
         let closing = queries.remove(self.id).is_some();
         drop(queries);
         // The next opening starts on an empty box again.
         if closing {
            refill_page_fields(&field);
            forget_page_focus(&field);
         }
         let (picker, _) =
            gpui::dropdown(shown, false, &[], self.checks, |div, at| self.pressable(div, at))?;
         return Some(gpui::push_div(block, wide(picker)));
      }
      let query = QUERIES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .entry(self.id.to_owned())
         .or_default()
         .clone();
      let found = closest_labels(
         &query,
         self.options.iter().map(|(label, ..)| label.as_str()),
      );
      let labels = found
         .iter()
         .map(|&at| {
            let (label, chosen, _) = &self.options[at];
            (label.as_str(), *chosen)
         })
         .collect::<Vec<_>>();
      let (picker, menu) = gpui::dropdown(shown, true, &labels, self.checks, |div, at| {
         self.pressable(div, at.map(|at| found[at]))
      })?;
      block = gpui::push_div(block, wide(picker));
      let id = self.id.to_owned();
      let on_change: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |text| {
         if let Some(query) = QUERIES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&id)
         {
            *query = text;
         }
         force_redraw();
      });
      block = field_block(search.window, search.app, block, &PageFieldSpec {
         id: &field,
         initial: "",
         placeholder: "Search",
         multiline: false,
         set: 0,
         focus: 1,
         keys: None,
         on_change: &on_change,
      })?;
      let menu = wide(menu?);
      let menu = scrollable(menu, &format!("{}-menu", self.id), MENU_HEIGHT);
      Some(gpui::push_div(block, menu))
   }
}

fn wide(mut div: RawDiv) -> RawDiv {
   gpui::style_div(&mut div, |s| s.length(s.at.size[0], W_FULL));
   div
}

#[cfg(test)]
mod tests {
   use super::closest_labels;

   #[test]
   fn the_closest_labels_come_first() {
      let labels = ["Old English", "English", "Bengali", "Chinese (Simplified)"];
      let found = |query| closest_labels(query, labels.into_iter());
      assert_eq!(found(""), [0, 1, 2, 3]);
      assert_eq!(found("eng"), [1, 0, 2]);
      assert_eq!(found(" SIMPL"), [3]);
      assert_eq!(found("zulu"), [0_usize; 0]);
   }
}
