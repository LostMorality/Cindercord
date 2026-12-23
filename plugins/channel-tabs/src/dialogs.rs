//! The dialogs for bookmarks and their folders.

use std::cell::RefCell;

use crate::{
   bookmarks::{
      BLACK,
      Bookmarks,
      Spot,
   },
   exports::sunbird::plugin::ui_handler::Event,
   icon_names,
   sunbird::plugin::{
      log::{
         Level,
         write,
      },
      types::Icon,
      ui::{
         self,
         Align,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Dialog,
         DialogSize,
         Input,
         InputStyle,
         Justify,
         Label,
         Mounted,
         Node,
         Scroll,
         Select,
         SelectEntry,
         Space,
         Stack,
         Text,
         TextStyle,
         UiError,
      },
   },
};

const ROOT: u32 = 100;
const SAVE: u32 = 101;
const CANCEL: u32 = 102;
const NAME: u32 = 103;
const FOLDER: u32 = 104;
const FOLDER_NAME: u32 = 105;
const FOLDER_COLOR: u32 = 106;
const CHOOSE_ICON: u32 = 107;
const DEFAULT_ICON: u32 = 108;
const PICKER_ROOT: u32 = 109;
const ICON_COLOR: u32 = 110;
const ICON_SEARCH: u32 = 111;
const PICKER_CLOSE: u32 = 112;
const PLAIN: u32 = 113;
/// The first icon's tag, the others follow.
const ICONS: u32 = 10_000;
/// The entry that makes a new folder.
const NEW: &str = "-1";

/// The outline around a folder's preview and around each icon to choose from.
const OUTLINED: BoxStyle = BoxStyle {
   row:          true,
   gap:          0,
   align:        Align::Center,
   justify:      Justify::Start,
   wrap:         false,
   fill:         false,
   width:        None,
   min_width:    None,
   max_width:    None,
   height:       None,
   padding:      (0, 0),
   margin:       (0, 0),
   background:   None,
   border:       None,
   border_width: 1,
   radius:       8,
   opacity:      1.0,
   hover:        None,
   pressable:    false,
};
const BORDER: &str = "border-subtle";

/// A folder that has no icon of its own.
const FOLDER_SHAPE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M20 7H12L10.553 5.106C10.214 4.428 9.521 4 8.764 4H3C2.447 4 2 4.447 2 5V19C2 20.104 2.895 21 4 21H20C21.104 21 22 20.104 22 19V9C22 7.896 21.104 7 20 7Z"/></svg>"#;

/// What a dialog is about.
#[derive(Clone, Copy)]
enum About {
   Bookmark(Spot),
   Folder(usize),
   /// The bookmark that goes into a folder.
   Filing(Spot),
   Delete(usize),
}

/// How a folder looks.
#[derive(Clone, Default)]
struct Look {
   name:  String,
   color: String,
   icon:  Option<String>,
}

struct Shown {
   _mounted: Mounted,
   about:    About,
   name:     String,
   other:    String,
   look:     Look,
   picked:   String,
   root:     Node,
   fields:   Option<Node>,
   chip:     Option<Chip>,
   /// The folder's own color picker, which follows the icon picker's.
   swatch:   Option<Node>,
   actions:  Option<Node>,
   default:  Option<Node>,
}

struct Picker {
   _mounted: Mounted,
   grid:     Node,
   preview:  Chip,
   icons:    Vec<Choice>,
   within:   Vec<bool>,
}

thread_local! {
   static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
   static PICKER: RefCell<Option<Picker>> = const { RefCell::new(None) };
}

fn column() -> Result<Node, UiError> {
   Node::create(
      ROOT,
      &Component::Column(Stack {
         gap:   Space::Sm,
         align: Align::Stretch,
         wrap:  false,
      }),
   )
}

fn row() -> Result<Node, UiError> {
   Node::create(
      PLAIN,
      &Component::Row(Stack {
         gap:   Space::Sm,
         align: Align::Center,
         wrap:  false,
      }),
   )
}

fn words(value: &str, style: TextStyle) -> Result<Node, UiError> {
   Node::create(
      PLAIN,
      &Component::Text(Text {
         value: value.to_owned(),
         style,
         color: None,
      }),
   )
}

fn input(tag: u32, initial: &str, placeholder: &str, style: InputStyle) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Input(Input {
         initial: initial.to_owned(),
         placeholder: placeholder.to_owned(),
         style,
         multiline: false,
      }),
   )
}

fn button(tag: u32, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled: false,
      }),
   )
}

/// The color `#rgb` or `#rrggbb` stands for.
pub fn color(text: &str) -> u32 {
   let digits = text.trim_start_matches('#');
   let Ok(value) = u32::from_str_radix(digits, 16) else {
      return 0;
   };
   if digits.len() == 3 {
      let spread = |shift: u32| ((value >> shift) & 0xF) * 0x11;
      (spread(8) << 16) | (spread(4) << 8) | spread(0)
   } else {
      value & 0x00FF_FFFF
   }
}

impl Look {
   fn name(&self) -> &str {
      let name = self.name.trim();
      if name.is_empty() { "Folder" } else { name }
   }

   fn icon(&self) -> Component {
      Component::Icon(self.icon.as_deref().map_or_else(
         || Icon::Svg(FOLDER_SHAPE.to_owned()),
         |name| Icon::Mana(icon_name(Some(name)).to_owned()),
      ))
   }

   fn label(&self) -> Label {
      Label {
         text:    self.name().to_owned(),
         size:    14,
         weight:  400,
         color:   None,
         opacity: 1.0,
         clip:    true,
      }
   }
}

/// How the folder looks in the bar.
struct Chip {
   node:  Node,
   icon:  Node,
   label: Node,
}

impl Chip {
   fn new(look: &Look) -> Result<Self, UiError> {
      let node = Node::create_box(PLAIN, &BoxStyle {
         gap: 8,
         padding: (10, 6),
         margin: (12, 0),
         border: Some(BORDER.to_owned()),
         ..OUTLINED
      })?;
      let icon = Node::create(PLAIN, &look.icon())?;
      let label = Node::create_label(PLAIN, &look.label())?;
      _ = icon.set_active_color(Some(color(&look.color)));
      node.insert(&icon, None);
      node.insert(&label, None);
      // A column stretches its children, a row leaves the chip as wide as its
      // content.
      let line = row()?;
      line.insert(&node, None);
      Ok(Self {
         node: line,
         icon,
         label,
      })
   }

   fn show(&self, look: &Look) {
      _ = self.icon.update(&look.icon());
      _ = self.icon.set_active_color(Some(color(&look.color)));
      _ = self.label.update_label(&look.label());
   }
}

/// One of the icons to choose from.
struct Choice {
   name: String,
   node: Node,
   icon: Node,
}

impl Choice {
   fn new(tag: u32, name: String, look: &Look) -> Result<Self, UiError> {
      let chosen = look.icon.is_some() && icon_name(look.icon.as_deref()) == name;
      let background = if chosen {
         "background-modifier-hover"
      } else {
         "background-secondary"
      };
      let node = Node::create_box(tag, &BoxStyle {
         justify: Justify::Center,
         fill: true,
         height: Some(52),
         border: Some(BORDER.to_owned()),
         background: Some(background.to_owned()),
         pressable: true,
         ..OUTLINED
      })?;
      let icon = Node::create(PLAIN, &Component::Icon(Icon::Mana(name.clone())))?;
      _ = icon.set_active_color(Some(color(&look.color)));
      node.insert(&icon, None);
      Ok(Self { name, node, icon })
   }
}

/// Discord's name of a folder's icon.
pub fn icon_name(saved: Option<&str>) -> &str {
   saved.map_or("Folder", |name| name.strip_suffix("Icon").unwrap_or(name))
}

impl Shown {
   /// The fields for how a folder looks.
   fn appearance(&mut self) -> Result<Node, UiError> {
      let fields = column()?;
      let chip = Chip::new(&self.look)?;
      let actions = row()?;
      actions.insert(
         &button(CHOOSE_ICON, "Choose Icon", ButtonStyle::Primary)?,
         None,
      );
      let default = button(DEFAULT_ICON, "Use Default Icon", ButtonStyle::Secondary)?;
      if self.look.icon.is_some() {
         actions.insert(&default, None);
      }
      let swatch = Node::create_color_picker(FOLDER_COLOR, color(&self.look.color))?;
      for node in [
         &words("Folder Name", TextStyle::Label)?,
         &input(FOLDER_NAME, &self.look.name, "Folder", InputStyle::Plain)?,
         &words("Folder Color", TextStyle::Label)?,
         &swatch,
         &words("Folder Icon", TextStyle::Label)?,
         &chip.node,
         &actions,
      ] {
         fields.insert(node, None);
      }
      self.chip = Some(chip);
      self.swatch = Some(swatch);
      self.actions = Some(actions);
      self.default = Some(default);
      Ok(fields)
   }

   /// Shows the look after it changed.
   fn show_look(&self) {
      if let Some(chip) = &self.chip {
         chip.show(&self.look);
      }
      PICKER.with_borrow(|picker| {
         if let Some(picker) = picker {
            picker.preview.show(&self.look);
            for choice in &picker.icons {
               _ = choice.icon.set_active_color(Some(color(&self.look.color)));
            }
         }
      });
   }

   fn show_default(&self, on: bool) {
      if let (Some(actions), Some(default)) = (&self.actions, &self.default) {
         if on {
            actions.insert(default, None);
         } else {
            actions.remove(default);
         }
      }
   }
}

fn open(
   title: &str,
   about: About,
   save: (&str, ButtonStyle),
   other: String,
   look: Look,
   fill: impl FnOnce(&mut Shown) -> Result<(), UiError>,
) {
   let made = (|| {
      let root = column()?;
      let footer = row()?;
      footer.insert(&button(CANCEL, "Cancel", ButtonStyle::Secondary)?, None);
      footer.insert(&button(SAVE, save.0, save.1)?, None);
      let dialog = Dialog {
         title:    title.to_owned(),
         subtitle: None,
         size:     DialogSize::Small,
      };
      let mounted = ui::open_narrow_dialog(&dialog, &root, Some(&footer))?;
      let mut shown = Shown {
         _mounted: mounted,
         about,
         name: String::new(),
         other,
         look,
         picked: NEW.to_owned(),
         root,
         fields: None,
         chip: None,
         swatch: None,
         actions: None,
         default: None,
      };
      fill(&mut shown)?;
      Ok::<_, UiError>(shown)
   })();
   match made {
      Ok(shown) => SHOWN.set(Some(shown)),
      Err(err) => {
         write(
            Level::Warn,
            &format!("no dialog \"{title}\": {}", err.name()),
         )
      },
   }
}

/// `Edit Bookmark`, for a bookmark or a folder. `usual` is the name it has
/// without its own.
pub fn edit(marks: &Bookmarks, spot: Spot, usual: String) {
   let save = ("Save", ButtonStyle::Primary);
   if spot.1.is_none()
      && let Some(folder) = marks.folder(spot.0)
   {
      let look = Look {
         name:  if folder.name == "Folder" {
            String::new()
         } else {
            folder.name.clone()
         },
         color: if folder.color.is_empty() {
            BLACK.to_owned()
         } else {
            folder.color.clone()
         },
         icon:  folder.icon.clone(),
      };
      open(
         "Edit Bookmark",
         About::Folder(spot.0),
         save,
         usual,
         look,
         |shown| {
            let fields = shown.appearance()?;
            shown.root.insert(&fields, None);
            shown.fields = Some(fields);
            Ok(())
         },
      );
      return;
   }
   let Some(entry) = marks.entry(spot) else {
      return;
   };
   open(
      "Edit Bookmark",
      About::Bookmark(spot),
      save,
      usual,
      Look::default(),
      |shown| {
         if entry.name != shown.other {
            shown.name = entry.name;
         }
         shown
            .root
            .insert(&words("Bookmark Name", TextStyle::Label)?, None);
         shown.root.insert(
            &input(NAME, &shown.name, &shown.other, InputStyle::Plain)?,
            None,
         );
         Ok(())
      },
   );
}

/// `Add Bookmark to Folder`.
pub fn file(marks: &Bookmarks, spot: Spot) {
   let mut entries = marks
      .list
      .iter()
      .enumerate()
      .filter(|(_, held)| held.folder)
      .map(|(at, held)| {
         SelectEntry {
            value: at.to_string(),
            label: held.name.clone(),
         }
      })
      .collect::<Vec<_>>();
   entries.push(SelectEntry {
      value: NEW.to_owned(),
      label: "Create one".to_owned(),
   });
   let look = Look {
      color: BLACK.to_owned(),
      ..Look::default()
   };
   let save = ("Save", ButtonStyle::Primary);
   open(
      "Add Bookmark to Folder",
      About::Filing(spot),
      save,
      String::new(),
      look,
      |shown| {
         shown
            .root
            .insert(&words("Select a folder", TextStyle::Label)?, None);
         let select = Select {
            entries,
            selected: Some(NEW.to_owned()),
         };
         shown
            .root
            .insert(&Node::create_select(FOLDER, &select)?, None);
         let fields = shown.appearance()?;
         shown.root.insert(&fields, None);
         shown.fields = Some(fields);
         Ok(())
      },
   );
}

/// Asks before a folder goes with what is in it.
pub fn delete(at: usize) {
   let danger = ("Delete", ButtonStyle::Danger);
   open(
      "Are you sure?",
      About::Delete(at),
      danger,
      String::new(),
      Look::default(),
      |shown| {
         let text = "Deleting a bookmark folder will also delete all bookmarks within it.";
         shown.root.insert(&words(text, TextStyle::Body)?, None);
         Ok(())
      },
   );
}

fn choose_icon() {
   let names = icon_names();
   let made = SHOWN.with_borrow(|shown| {
      let shown = shown.as_ref()?;
      Some((|| {
         let root = Node::create(
            PICKER_ROOT,
            &Component::Column(Stack {
               gap:   Space::Sm,
               align: Align::Stretch,
               wrap:  false,
            }),
         )?;
         let preview = Chip::new(&shown.look)?;
         let grid = Node::create(
            PLAIN,
            &Component::Scroll(Scroll {
               max_height: Some(320),
               columns:    6,
            }),
         )?;
         let hint = format!("Search {} icons...", names.len());
         for node in [
            &words("Preview", TextStyle::Label)?,
            &preview.node,
            &words("Icon Color", TextStyle::Label)?,
            &Node::create_color_picker(ICON_COLOR, color(&shown.look.color))?,
            &words("Search", TextStyle::Label)?,
            &input(ICON_SEARCH, "", &hint, InputStyle::Search)?,
            &grid,
         ] {
            root.insert(node, None);
         }
         let mut icons = Vec::with_capacity(names.len());
         for (tag, name) in (ICONS..).zip(names) {
            let choice = Choice::new(tag, name, &shown.look)?;
            grid.insert(&choice.node, None);
            icons.push(choice);
         }
         let footer = row()?;
         footer.insert(
            &button(PICKER_CLOSE, "Close", ButtonStyle::Secondary)?,
            None,
         );
         let dialog = Dialog {
            title:    "Choose Folder Icon".to_owned(),
            subtitle: None,
            size:     DialogSize::Small,
         };
         let mounted = ui::open_narrow_dialog(&dialog, &root, Some(&footer))?;
         Ok::<_, UiError>(Picker {
            _mounted: mounted,
            grid,
            preview,
            within: vec![true; icons.len()],
            icons,
         })
      })())
   });
   match made {
      Some(Ok(picker)) => PICKER.set(Some(picker)),
      Some(Err(err)) => write(Level::Warn, &format!("no icon picker: {}", err.name())),
      None => {},
   }
}

fn search(text: &str) {
   let text = text.trim().to_lowercase();
   PICKER.with_borrow_mut(|picker| {
      let Some(picker) = picker else {
         return;
      };
      for (choice, within) in picker.icons.iter().zip(&picker.within) {
         if *within {
            picker.grid.remove(&choice.node);
         }
      }
      for (choice, within) in picker.icons.iter().zip(&mut picker.within) {
         *within = format!("{}Icon", choice.name)
            .to_lowercase()
            .contains(&text);
         if *within {
            picker.grid.insert(&choice.node, None);
         }
      }
   });
}

fn set_icon(name: Option<String>) {
   SHOWN.with_borrow_mut(|shown| {
      if let Some(shown) = shown {
         let had = shown.look.icon.is_some();
         shown.look.icon = name;
         if had != shown.look.icon.is_some() {
            shown.show_default(!had);
         }
         shown.show_look();
      }
   });
}

fn change(with: impl FnOnce(&mut Shown)) {
   SHOWN.with_borrow_mut(|shown| {
      if let Some(shown) = shown {
         with(shown);
      }
   });
}

pub fn close() {
   PICKER.set(None);
   SHOWN.set(None);
}

fn save(marks: &mut Bookmarks) -> bool {
   let Some(shown) = SHOWN.take() else {
      return false;
   };
   let look = &shown.look;
   match shown.about {
      About::Bookmark(spot) => {
         let name = if shown.name.is_empty() {
            &shown.other
         } else {
            &shown.name
         };
         marks.rename(spot, name.clone());
      },
      About::Folder(at) => {
         if let Some(folder) = marks.folder_mut(at) {
            look.name().clone_into(&mut folder.name);
            folder.color.clone_from(&look.color);
            folder.icon.clone_from(&look.icon);
         }
      },
      About::Filing(spot) => {
         let folder = shown
            .picked
            .parse()
            .unwrap_or_else(|_| marks.add_folder(look.name(), &look.color, look.icon.clone()));
         marks.file(spot, Some(folder));
      },
      About::Delete(at) => {
         marks.remove(Spot(at, None));
      },
   }
   true
}

/// Something in a dialog was used. Says whether `marks` changed.
pub fn event(tag: u32, event: Event, marks: &mut Bookmarks) -> bool {
   match (tag, event) {
      (SAVE, Event::Press) | (NAME | FOLDER_NAME, Event::Submit(_)) => return save(marks),
      (CANCEL, Event::Press) | (ROOT, Event::Dismissed) => close(),
      (NAME, Event::Input(text)) => change(|shown| shown.name = text),
      (FOLDER, Event::Input(value)) => {
         change(|shown| {
            let (was, is) = (shown.picked == NEW, value == NEW);
            shown.picked = value;
            if let Some(fields) = &shown.fields {
               match (was, is) {
                  (true, false) => shown.root.remove(fields),
                  (false, true) => shown.root.insert(fields, None),
                  _ => {},
               }
            }
         });
      },
      (FOLDER_NAME, Event::Input(text)) => {
         change(|shown| {
            shown.look.name = text;
            shown.show_look();
         });
      },
      (FOLDER_COLOR | ICON_COLOR, Event::Input(text)) => {
         change(|shown| {
            shown.look.color = text;
            if tag == ICON_COLOR
               && let Some(swatch) = &shown.swatch
            {
               _ = swatch.update_color_picker(color(&shown.look.color));
            }
            shown.show_look();
         });
      },
      (CHOOSE_ICON, Event::Press) => choose_icon(),
      (DEFAULT_ICON, Event::Press) => set_icon(None),
      (ICON_SEARCH, Event::Input(text)) => search(&text),
      (PICKER_CLOSE, Event::Press) | (PICKER_ROOT, Event::Dismissed) => PICKER.set(None),
      (ICONS.., Event::Press) => {
         let name = PICKER.with_borrow(|picker| {
            let at = usize::try_from(tag - ICONS).ok()?;
            picker
               .as_ref()?
               .icons
               .get(at)
               .map(|choice| format!("{}Icon", choice.name))
         });
         if name.is_some() {
            set_icon(name);
            PICKER.set(None);
         }
      },
      _ => {},
   }
   false
}

#[cfg(test)]
mod tests {
   use super::color;

   #[test]
   fn both_ways_to_write_a_color_are_read() {
      assert_eq!(color("#fff"), 0x00FF_FFFF);
      assert_eq!(color("#f23f42"), 0x00F2_3F42);
      assert_eq!(color("red"), 0);
   }
}
