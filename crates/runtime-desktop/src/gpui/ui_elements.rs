//! "Manage plugin UI elements": which plugins' buttons show on the chat bar
//! and over messages.

use std::sync::Arc;

use phoenix_runtime::{
   Align,
   BoxStyle,
   DialogSize,
   IconSpec,
   Justify,
   LabelStyle,
   PageEvent,
   PageKind,
   PageNode,
   Space,
   plugin_shelf::{
      self,
      Buttons,
   },
};

use super::themes::{
   next_tree,
   node,
};
use crate::modal::{
   ModalSection,
   PageModalSpec,
};

/// The nodes of one button's row.
const ROW_KEYS: u32 = 5;
/// How many rows' keys a section's own nodes take, before its buttons'.
const OWN_ROWS: usize = 2;
/// Where the message buttons' nodes start.
const MESSAGE_KEYS: u32 = 1 << 16;
/// An empty square, for a plugin whose button has no icon to show.
const PLACEHOLDER: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path \
                           fill-rule=\"evenodd\" d=\"M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 \
                           0 0 1-2-2V5a2 2 0 0 1 2-2Zm0 2v14h14V5H5Z\"/></svg>";

type Owner = (String, Option<IconSpec>);

fn owners(buttons: Buttons) -> Vec<Owner> {
   match buttons {
      Buttons::Chat => crate::composer::buttons::owners(),
      Buttons::Message => crate::context_menu::toolbar_owners(),
   }
}

/// Opens the window. What it lists stays as it is while it is open.
pub(super) fn open() {
   let listed = Arc::new([owners(Buttons::Chat), owners(Buttons::Message)]);
   let tree = next_tree();
   let free = Arc::new(move || crate::modal::recycle_page_later(None, &[tree]));
   let shown = Arc::new(std::sync::OnceLock::new());
   let id = crate::modal::open_page_freeing(spec(tree, &listed, &shown), free);
   let _ = shown.set(id);
}

fn spec(
   tree: u64,
   listed: &Arc<[Vec<Owner>; 2]>,
   shown: &Arc<std::sync::OnceLock<u64>>,
) -> PageModalSpec {
   let mut root = node(0, PageKind::Column {
      gap:   Space::Xl,
      align: Align::Stretch,
   });
   root.children = vec![
      section(
         1,
         "Chatbar Buttons",
         "These are the buttons on the right side of the chat input bar",
         Buttons::Chat,
         &listed[0],
      ),
      section(
         MESSAGE_KEYS,
         "Message Popover Buttons",
         "These are the floating buttons on the right when you hover over a message",
         Buttons::Message,
         &listed[1],
      ),
   ];
   let on_event = {
      let (listed, shown) = (Arc::clone(listed), Arc::clone(shown));
      Arc::new(move |event| {
         let PageEvent::Toggled(key, on) = event else {
            return;
         };
         let Some((buttons, plugin)) = toggled(key, &listed) else {
            return;
         };
         if !plugin_shelf::set_hidden(buttons, plugin, !on) {
            phoenix_ui_desktop::toast("Your choice could not be saved");
         }
         if buttons == Buttons::Chat {
            crate::composer::buttons::redraw();
         }
         if let Some(&id) = shown.get() {
            crate::modal::replace_page(id, spec(tree, &listed, &shown));
         }
      })
   };
   PageModalSpec {
      title:    "Manage plugin UI elements".to_owned(),
      sections: vec![
         ModalSection::Dialog {
            subtitle: None,
            size:     DialogSize::Medium,
         },
         ModalSection::Tree {
            label: None,
            page: tree,
            root,
            on_event,
         },
         ModalSection::Footer(Vec::new()),
      ],
      frames:   Vec::new(),
   }
}

/// The plugin whose switch is node `key`, and which of its buttons it is for.
fn toggled(key: u32, listed: &[Vec<Owner>; 2]) -> Option<(Buttons, &str)> {
   let (buttons, first, owners) = if key >= MESSAGE_KEYS {
      (Buttons::Message, MESSAGE_KEYS, &listed[1])
   } else {
      (Buttons::Chat, 1, &listed[0])
   };
   let at = usize::try_from(key.checked_sub(first)? / ROW_KEYS).ok()?;
   let (plugin, _) = owners.get(at.checked_sub(OWN_ROWS)?)?;
   Some((buttons, plugin))
}

fn section(
   first: u32,
   title: &str,
   description: &str,
   buttons: Buttons,
   owners: &[Owner],
) -> PageNode {
   let mut rows = node(first + 1, PageKind::Column {
      gap:   Space::Lg,
      align: Align::Stretch,
   });
   if owners.is_empty() {
      rows.children.push(label(
         first + 2,
         "Buttons of enabled plugins will appear here.",
         16,
         500,
         Some("text-muted"),
      ));
   }
   for (row, (plugin, icon)) in (2..).zip(owners) {
      let key = first + row * ROW_KEYS;
      let mut line = node(key, row_box());
      let mut named = node(key + 1, row_box());
      if let PageKind::Box(style) = &mut named.kind {
         style.gap = 16;
         style.justify = Justify::Start;
      }
      named.children = vec![
         node(key + 2, PageKind::Icon {
            icon:  icon
               .clone()
               .unwrap_or_else(|| IconSpec::Svg(PLACEHOLDER.to_owned())),
            color: None,
         }),
         label(
            key + 3,
            &phoenix_runtime::debug::shown_name(plugin),
            16,
            600,
            None,
         ),
      ];
      line.children = vec![
         named,
         node(key + 4, PageKind::Toggle {
            label: String::new(),
            on:    !plugin_shelf::is_hidden(buttons, plugin),
         }),
      ];
      rows.children.push(line);
   }
   let mut section = node(first, PageKind::Column {
      gap:   Space::Lg,
      align: Align::Stretch,
   });
   let mut head = node(first + 3, PageKind::Column {
      gap:   Space::Sm,
      align: Align::Stretch,
   });
   head.children = vec![
      label(first + 4, title, 20, 600, None),
      label(first + 5, description, 14, 400, Some("text-subtle")),
   ];
   section.children = vec![head, rows];
   section
}

fn row_box() -> PageKind {
   PageKind::Box(Box::new(BoxStyle {
      row:          true,
      gap:          8,
      align:        Align::Center,
      justify:      Justify::Between,
      wrap:         false,
      fill:         true,
      width:        None,
      min_width:    None,
      max_width:    None,
      height:       None,
      padding:      (0, 0),
      margin:       (0, 0),
      background:   None,
      border:       None,
      border_width: 0,
      radius:       0,
      opacity:      1.0,
      hover:        None,
      pressable:    false,
   }))
}

fn label(key: u32, text: &str, size: u32, weight: u32, color: Option<&str>) -> PageNode {
   node(
      key,
      PageKind::Label(LabelStyle {
         chat: false,
         text: text.to_owned(),
         size,
         weight,
         color: color.map(str::to_owned),
         opacity: 1.0,
         clip: false,
         font: None,
         lines: None,
      }),
   )
}

#[cfg(test)]
mod tests {
   use phoenix_runtime::plugin_shelf::Buttons;

   use super::{
      MESSAGE_KEYS,
      PageNode,
      section,
      toggled,
   };

   fn keys(node: &PageNode, into: &mut Vec<u32>) {
      into.push(node.key);
      for child in &node.children {
         keys(child, into);
      }
   }

   #[test]
   fn a_switch_names_its_own_plugin() {
      let owned = |names: &[&str]| {
         names
            .iter()
            .map(|name| ((*name).to_owned(), None))
            .collect::<Vec<_>>()
      };
      let listed = [owned(&["one", "two"]), owned(&["three"])];
      let mut found = Vec::new();
      let mut all = vec![0];
      for (first, buttons, owners) in [
         (1, Buttons::Chat, &listed[0]),
         (MESSAGE_KEYS, Buttons::Message, &listed[1]),
      ] {
         let section = section(first, "", "", buttons, owners);
         keys(&section, &mut all);
         for row in &section.children[1].children {
            found.push(toggled(row.children[1].key, &listed).unwrap());
         }
      }
      assert_eq!(found, [
         (Buttons::Chat, "one"),
         (Buttons::Chat, "two"),
         (Buttons::Message, "three")
      ]);
      let count = all.len();
      all.sort_unstable();
      all.dedup();
      assert_eq!(all.len(), count, "every node has a key of its own");
      assert!(toggled(1, &listed).is_none());
      assert!(toggled(500, &listed).is_none());
   }
}
