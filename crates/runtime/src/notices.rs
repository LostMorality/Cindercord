// SPDX-License-Identifier: GPL-3.0-or-later
//! The repository's NOTICE and the full licence texts it points to, built
//! into every loader so the settings pages can show them: a loader carries
//! its licences wherever it is copied.

/// The NOTICE file: what Cindercord is built on and each part's licence.
pub const NOTICE: &str = include_str!("../../../NOTICE");

/// A licence whose full text ships with Cindercord.
pub struct License {
   /// Its name as a button shows it, 21 characters at most.
   pub name: &'static str,
   pub text: &'static str,
}

/// Every licence NOTICE names, Cindercord's own first.
pub const LICENSES: [License; 8] = [
   License {
      name: "GPL-3.0",
      text: include_str!("../../../LICENSES/GPL-3.0-or-later.txt"),
   },
   License {
      name: "EUPL-1.2",
      text: include_str!("../../../LICENSES/EUPL-1.2.txt"),
   },
   License {
      name: "MIT",
      text: include_str!("../../../LICENSES/MIT.txt"),
   },
   License {
      name: "Apache-2.0",
      text: include_str!("../../../LICENSES/Apache-2.0.txt"),
   },
   License {
      name: "LLVM exception",
      text: include_str!("../../../LICENSES/LLVM-exception.txt"),
   },
   License {
      name: "wxWindows 3.1 (Frida)",
      text: include_str!("../../../LICENSES/Frida.txt"),
   },
   License {
      name: "ShadowHook",
      text: include_str!("../../../LICENSES/ShadowHook.txt"),
   },
   License {
      name: "QuickJS",
      text: include_str!("../../../LICENSES/QuickJS.txt"),
   },
];

/// Licence text per block a page shows: whole paragraphs, about this many
/// bytes at most, so a long licence is a few dozen text nodes.
const BLOCK: usize = 3000;

/// NOTICE's parts, as (heading, paragraphs).
///
/// A heading is a line underlined with `-` or `=`. The lines of a paragraph
/// are joined, since NOTICE is wrapped for an editor, and a `- ` list item
/// starts a line of its own.
#[must_use]
pub fn notice_parts() -> Vec<(String, Vec<String>)> {
   let mut parts: Vec<(String, Vec<String>)> = Vec::new();
   for paragraph in paragraphs(NOTICE) {
      let lines = paragraph.lines().map(str::trim).collect::<Vec<_>>();
      let (heading, body) = match lines.as_slice() {
         [heading, rule, rest @ ..] if is_rule(rule) => (Some(*heading), rest),
         _ => (None, lines.as_slice()),
      };
      if let Some(heading) = heading {
         parts.push((heading.to_owned(), Vec::new()));
      }
      let mut text = String::new();
      for line in body {
         if line.starts_with("- ") && !text.is_empty() {
            text.push('\n');
         } else if !text.is_empty() {
            text.push(' ');
         }
         text.push_str(line);
      }
      if text.is_empty() {
         continue;
      }
      if parts.is_empty() {
         parts.push((String::new(), Vec::new()));
      }
      if let Some((_, texts)) = parts.last_mut() {
         texts.push(text);
      }
   }
   parts
}

/// `text` word for word, in blocks of whole paragraphs of about [`BLOCK`]
/// bytes (a longer paragraph is a block of its own).
#[must_use]
pub fn blocks(text: &str) -> Vec<String> {
   let mut blocks: Vec<String> = Vec::new();
   for paragraph in paragraphs(text) {
      match blocks.last_mut() {
         Some(block) if block.len() + paragraph.len() + 2 <= BLOCK => {
            block.push_str("\n\n");
            block.push_str(&paragraph);
         },
         _ => blocks.push(paragraph),
      }
   }
   blocks
}

/// The paragraphs of `text`, split at blank lines, with each line's trailing
/// spaces and the paragraph's leading and trailing newlines taken off.
fn paragraphs(text: &str) -> Vec<String> {
   let mut found = Vec::new();
   let mut current: Vec<&str> = Vec::new();
   for line in text.lines().map(str::trim_end) {
      if line.is_empty() {
         if !current.is_empty() {
            found.push(current.join("\n"));
            current.clear();
         }
      } else {
         current.push(line);
      }
   }
   if !current.is_empty() {
      found.push(current.join("\n"));
   }
   found
}

fn is_rule(line: &str) -> bool {
   line.len() >= 3 && (line.chars().all(|char| char == '-') || line.chars().all(|char| char == '='))
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn notice_parts_follow_its_headings() {
      let parts = notice_parts();
      let headings = parts
         .iter()
         .map(|(heading, _)| heading.as_str())
         .collect::<Vec<_>>();
      for wanted in [
         "Cindercord",
         "Sunbird (formerly phoenix-unlock)",
         "Equicord",
         "Wasmtime",
         "Frida",
      ] {
         assert!(headings.contains(&wanted), "{headings:?}");
      }
      let (_, first) = &parts[0];
      assert!(first[0].starts_with(crate::CREDIT), "{first:?}");
      for (heading, texts) in &parts {
         assert!(!texts.is_empty(), "{heading}");
         for text in texts {
            assert!(!text.contains("  "), "{text}");
            assert!(!text.lines().any(is_rule), "{text}");
         }
      }
      let sunbird = &parts
         .iter()
         .find(|(heading, _)| heading.starts_with("Sunbird"))
         .expect("Sunbird")
         .1;
      assert!(
         sunbird
            .iter()
            .any(|text| text.starts_with("- Sunbird up to") && text.contains("\n- Sunbird from")),
         "{sunbird:?}"
      );
   }

   #[test]
   fn blocks_keep_every_word() {
      for license in &LICENSES {
         assert!(license.name.chars().count() <= 21, "{}", license.name);
         let shown = blocks(license.text).join("\n\n");
         assert_eq!(
            shown,
            paragraphs(license.text).join("\n\n"),
            "{}",
            license.name
         );
         let words = |text: &str| {
            text
               .split_whitespace()
               .map(str::to_owned)
               .collect::<Vec<_>>()
         };
         assert_eq!(words(&shown), words(license.text), "{}", license.name);
         assert!(
            blocks(license.text).len() > 1 || license.text.len() < BLOCK,
            "{}",
            license.name
         );
      }
      assert!(LICENSES[0].text.contains("GNU GENERAL PUBLIC LICENSE"));
      assert!(
         LICENSES[1]
            .text
            .contains("EUROPEAN UNION PUBLIC LICENCE v. 1.2")
      );
      // Code compiled into the loaders keeps its copyright lines, in NOTICE
      // and with its licence text.
      for (name, holder) in [
         ("ShadowHook", "Copyright (c) 2021-2026 ByteDance Inc."),
         ("QuickJS", "Copyright (c) 2017-2026 Fabrice Bellard"),
         ("QuickJS", "Copyright (c) 2017-2024 Charlie Gordon"),
      ] {
         let license = LICENSES
            .iter()
            .find(|license| license.name == name)
            .expect(name);
         assert!(license.text.contains(holder), "{name}: {holder}");
         assert!(
            license.text.contains("Permission is hereby granted"),
            "{name}"
         );
         assert!(NOTICE.contains(holder), "{holder}");
      }
   }

   #[test]
   fn blocks_split_at_paragraphs() {
      let long = "word ".repeat(400);
      let text = format!("{long}\n\n{long}\n\nshort\n");
      let shown = blocks(&text);
      assert_eq!(shown.len(), 2, "{shown:?}");
      assert!(shown[1].ends_with("\n\nshort"));
   }
}
