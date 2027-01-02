//! The Changelog tab: what the newest release of the update feed changed.

use phoenix_runtime::update::{
   self,
   ChangelogSection,
};

use super::{
   Builder,
   RawDiv,
};

/// What the page says before a check answered, or where the feed lists nothing.
const NONE: &str = "No changes to show. Check for updates on the Updater page to look again.";

pub(super) fn render_tab(b: &Builder, mut root: RawDiv) -> RawDiv {
   if let Some(title) = b.text_line_weighted("Recent Changes", b.theme.text, 16.0, Some(600.0)) {
      root = b.push_div(root, title);
   }
   let sections = listed(update::changelog());
   if sections.is_empty() {
      if let Some(line) = b.text_line(NONE, b.theme.muted, 14.0) {
         root = b.push_div(root, line);
      }
      return root;
   }
   for section in sections {
      let mut card = b.card(6.0, 12.0, 8.0, 0.20);
      if let Some(title) =
         b.text_line_weighted(&section.title, b.theme.text, 16.0, Some(600.0))
      {
         card = b.push_div(card, title);
      }
      for item in &section.items {
         if let Some(line) = b.text_line(item, b.theme.muted, 14.0) {
            card = b.push_div(card, line);
         }
      }
      root = b.push_div(root, card);
   }
   root
}

/// The sections that say something.
fn listed(sections: Vec<ChangelogSection>) -> Vec<ChangelogSection> {
   sections
      .into_iter()
      .filter(|section| !section.title.trim().is_empty() || !section.items.is_empty())
      .collect()
}

#[cfg(test)]
mod tests {
   use super::{
      ChangelogSection,
      listed,
   };

   #[test]
   fn an_empty_section_gets_no_card() {
      let named = ChangelogSection {
         title: "New plugins".to_owned(),
         items: vec!["A: does a".to_owned()],
      };
      assert_eq!(
         listed(vec![ChangelogSection::default(), named.clone()]),
         [named]
      );
   }
}
