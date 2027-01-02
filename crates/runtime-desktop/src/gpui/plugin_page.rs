//! A plugin's modal page: what it is and reaches, its actions, and its
//! settings while it is on.

use std::{
   ffi::c_void,
   ptr,
   sync::{
      Arc,
      Mutex,
      PoisonError,
   },
   time::Duration,
};

use phoenix_runtime::{
   Chosen,
   Control,
   DialogSize,
   IconSpec,
   PageNode,
   SliderMark,
   plugin_shelf::{
      self,
      Made,
      Origin,
   },
};

use super::{
   Action,
   BtnSize,
   BtnVariant,
   DesktopCompat,
   run,
   supports_accessories,
   themes,
};
use crate::{
   gpui,
   modal::{
      ChoiceOption,
      LinkIcon,
      ModalButton,
      ModalSection,
      OnPress,
      PageModalSpec,
      SettingField,
   },
   settings_pages,
};

/// The plugin and shortcut key waiting for keys on a plugin's page.
static RECORDING: Mutex<Option<(String, String)>> = Mutex::new(None);

/// The page the last gear or info icon opened and its plugin, rebuilt after
/// each change on it.
static PLUGIN_PAGE: Mutex<Option<PluginPage>> = Mutex::new(None);

#[derive(Clone)]
struct PluginPage {
   id:   u64,
   tree: u64,
   name: String,
}

/// The plugin and setting key whose dropdown is open on a plugin's page.
static OPEN_SELECT: Mutex<OpenSelect> = Mutex::new(OpenSelect {
   opened: 0,
   select: None,
});

struct OpenSelect {
   /// Counts plugin pages opened, so a toggle queued on a closed page does
   /// not open a dropdown on the next one.
   opened: u64,
   select: Option<(String, String)>,
}

/// Opens `name`'s settings page, or its details when it has no settings.
pub(super) fn open(name: &str, window: *mut c_void, app: *mut c_void) {
   // Without text elements every label and option on the page would be blank.
   if !supports_accessories() {
      log::warn!("desktop plugin page: GPUI text elements unavailable, not opening {name}");
      return;
   }
   crate::modal::refill_page_fields(&format!("sunbird-set-{name}-"));
   settings_pages::catch_up(name);
   stop_recording();
   {
      let mut open = OPEN_SELECT.lock().unwrap_or_else(PoisonError::into_inner);
      open.opened += 1;
      open.select = None;
   }
   let tree = themes::next_tree();
   if let Some(spec) = page(name, tree) {
      crate::modal::prime_page(&spec, app, window);
      let owner = name.to_owned();
      let free = Arc::new(move || {
         let mut trees = vec![tree];
         trees.extend(
            settings_pages::nodes_of(&owner)
               .iter()
               .map(|nodes| nodes.id),
         );
         crate::modal::recycle_page_later(None, &trees);
         // The same page opened over itself stays open.
         if page_id(&owner).is_none_or(|(_, shown)| shown == tree) {
            settings_pages::tell_own(&owner, false);
         }
      });
      // Held until it names this page: the one it replaces is freed on another
      // thread, which asks here whether its plugin's page is still open.
      let mut shown = PLUGIN_PAGE.lock().unwrap_or_else(PoisonError::into_inner);
      let id = crate::modal::open_page_freeing(spec, free);
      *shown = Some(PluginPage {
         id,
         tree,
         name: name.to_owned(),
      });
      drop(shown);
      settings_pages::tell_own(name, true);
   }
}

/// Opens `name`'s settings page for the plugin-store surface, off Discord's
/// UI thread: with no window to prime, its fields fill in when the page
/// first renders. False when this build cannot show the page or no plugin
/// is `name`.
pub fn open_from_store(name: &str) -> bool {
   if !supports_accessories() || !phoenix_runtime::plugins().iter().any(|plugin| plugin.name == name) {
      return false;
   }
   open(name, ptr::null_mut(), ptr::null_mut());
   true
}

/// The open plugin page's id, if it is `name`'s. A press handled after
/// another plugin's page opened must leave that page alone.
fn page_id(name: &str) -> Option<(u64, u64)> {
   PLUGIN_PAGE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|page| page.name == name)
      .map(|page| (page.id, page.tree))
}

#[cfg(windows)]
pub fn visible_page(name: &str) -> Option<u64> {
   page_id(name)
      .map(|(id, _)| id)
      .filter(|&id| crate::modal::page_open(id))
}

/// Shows `name`'s page again with what changed, from the page worker: a
/// plugin's call into the host holds what reading its settings waits for.
pub fn refresh_later(name: &str) {
   if page_id(name).is_none() {
      return;
   }
   let name = name.to_owned();
   crate::modal::page_work(move || {
      if let Some((id, tree)) = page_id(&name)
         && let Some(spec) = page(&name, tree)
      {
         crate::modal::replace_page(id, spec);
      }
   });
}

/// Shows `name`'s page again with what changed, and the cards under it.
pub(super) fn refresh(name: &str) {
   if let Some((id, tree)) = page_id(name)
      && let Some(spec) = page(name, tree)
   {
      crate::modal::replace_page(id, spec);
   }
   #[cfg(any(x86_desktop, target_os = "macos"))]
   crate::redraw::invalidate_or_fallback(&[
      crate::redraw::Target::Settings,
      crate::redraw::Target::Overlays,
   ]);
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   crate::modal::force_redraw();
}

fn page_button(
   label: &str,
   danger: bool,
   on_press: impl Fn() + Send + Sync + 'static,
) -> ModalButton {
   ModalButton {
      label: label.to_owned(),
      icon: None,
      size: None,
      danger,
      primary: false,
      look: None,
      on_press: Arc::new(on_press),
   }
}

/// Equicord's icons for a favorite, another plugin, its website and its source.
const STAR_FILLED: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path \
                           d=\"M10.81 2.86c.38-1.15 2-1.15 2.38 0l1.89 5.83h6.12c1.2 0 1.71 \
                           1.54.73 2.25l-4.95 3.6 1.9 5.82a1.25 1.25 0 0 1-1.93 1.4L12 \
                           18.16l-4.95 3.6c-.98.7-2.3-.25-1.92-1.4l1.89-5.82-4.95-3.6a1.25 1.25 0 \
                           0 1 .73-2.25h6.12l1.9-5.83Z\"/></svg>";
const STAR_OUTLINED: &str =
   "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path fill-rule=\"evenodd\" \
    d=\"M2.07 10.94a1.25 1.25 0 0 1 .73-2.25h6.12l1.9-5.83c.37-1.15 2-1.15 2.37 0l1.89 \
    5.83h6.12c1.2 0 1.71 1.54.73 2.25l-4.95 3.6 1.9 5.82a1.25 1.25 0 0 1-1.93 1.4L12 18.16l-4.95 \
    3.6c-.98.7-2.3-.25-1.92-1.4l1.89-5.82-4.95-3.6Zm11.55-.25h5.26l-4.25 3.09 1.62 \
    5-4.25-3.1-4.25 3.1 1.62-5-4.25-3.1h5.26l1.62-5 1.62 5Z\"/></svg>";
const WEBSITE: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path \
                       d=\"M12 2C6.486 2 2 6.486 2 12s4.486 10 10 10 10-4.486 10-10S17.514 2 12 \
                       2zM4 12c0-.899.156-1.762.431-2.569L6 11l2 2v2l2 2 1 1v1.931C7.061 19.436 4 \
                       16.072 4 12zm14.33 4.873C17.677 16.347 16.687 16 16 16v-1a2 2 0 0 \
                       0-2-2h-4v-3a2 2 0 0 0 2-2V7h1a2 2 0 0 0 2-2v-.411C17.928 5.778 20 8.65 20 \
                       12a7.947 7.947 0 0 1-1.67 4.873z\"/></svg>";
const GITHUB: &str =
   "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"-3 -3 30 30\"><path d=\"M12 0C5.37 0 0 \
    5.37 0 12c0 5.3 3.438 9.8 8.205 \
    11.385.6.11.82-.26.82-.577v-2.17c-3.338.726-4.042-1.61-4.042-1.61-.546-1.387-1.333-1.757-1.\
    333-1.757-1.09-.745.083-.73.083-.73 1.205.084 1.84 1.237 1.84 1.237 1.07 1.835 2.807 1.305 \
    3.492.998.108-.775.42-1.305.763-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.467-2.38 \
    1.235-3.22-.123-.303-.535-1.523.117-3.176 0 0 1.008-.322 3.3 1.23.957-.266 1.98-.398 3-.403 \
    1.02.005 2.043.137 3 .403 2.29-1.552 3.297-1.23 3.297-1.23.653 1.653.24 2.873.118 3.176.77.84 \
    1.233 1.91 1.233 3.22 0 4.61-2.803 5.625-5.475 5.92.43.37.823 1.102.823 2.222v3.293c0 \
    .32.218.694.825.577C20.565 21.797 24 17.298 24 12c0-6.63-5.37-12-12-12z\"/></svg>";

/// A plugin's modal, in Equicord's order: its description and tags, who made
/// it and what it reaches, its settings while it is on, then its actions with
/// the favorite star and links beside them.
fn page(name: &str, tree: u64) -> Option<PageModalSpec> {
   let plugin = phoenix_runtime::plugins()
      .into_iter()
      .find(|p| p.name == name)?;
   let title = phoenix_runtime::debug::shown_name(&plugin.name);
   let origin = plugin_shelf::origin(&plugin);
   let mut sections = vec![ModalSection::Dialog {
      subtitle: plugin.header.description.clone(),
      size:     DialogSize::Large,
   }];
   if !origin.tags.is_empty() {
      sections.push(ModalSection::Tags(origin.tags.clone()));
   }
   sections.push(ModalSection::Text {
      title: Some("About".to_owned()),
      text:  about(&plugin),
   });
   let nodes = settings_pages::nodes_of(name);
   let has_settings = !plugin.settings.is_empty() || !nodes.is_empty();
   let links = ModalSection::Links {
      buttons: page_actions(&plugin, &title, has_settings),
      icons:   link_icons(&plugin, &origin),
   };
   // Nothing under the window but its own last line, as Equicord's.
   let footer = ModalSection::Footer(Vec::new());
   if !has_settings {
      sections.push(ModalSection::Text {
         title: Some("Settings".to_owned()),
         text:  "There are no settings for this plugin.".to_owned(),
      });
      sections.extend([links, footer]);
      return Some(PageModalSpec {
         title,
         sections,
         frames: Vec::new(),
      });
   }
   if plugin.state.is_on() {
      sections.push(ModalSection::Settings);
      sections.extend(setting_sections(&plugin.name, &plugin.settings, tree, &nodes));
   } else {
      sections.push(ModalSection::Text {
         title: Some("Settings".to_owned()),
         text:  "Turn the plugin on to change them.".to_owned(),
      });
   }
   sections.extend([links, footer]);
   Some(PageModalSpec {
      title,
      sections,
      frames: Vec::new(),
   })
}

/// What the plugin is, reaches, supports on desktop, and last failed with.
fn about(plugin: &phoenix_runtime::PluginInfo) -> String {
   let mut about = Vec::new();
   match (&plugin.header.version, &plugin.header.author) {
      (Some(version), Some(author)) => about.push(format!("v{version} by {author}")),
      (Some(version), None) => about.push(format!("v{version}")),
      (None, Some(author)) => about.push(format!("By {author}")),
      (None, None) => {},
   }
   if plugin.permissions.is_empty() {
      about.push("No permissions".to_owned());
   } else {
      let labels = plugin
         .permissions
         .iter()
         .map(|permission| permission.label());
      about.push(format!("Reaches {}", labels.collect::<Vec<_>>().join(", ")));
   }
   match DesktopCompat::of(&plugin.name, &plugin.header.platform) {
      DesktopCompat::Full => {},
      DesktopCompat::Partial => about.push("Partial desktop support".to_owned()),
      DesktopCompat::Unsupported => about.push("Unsupported on this platform".to_owned()),
   }
   let broken = crate::holds::missing(&plugin.name);
   if plugin.state.is_on() && !broken.is_empty() {
      about.push(format!("Not working on this Discord build: {}", broken.join(", ")));
   }
   if let Some(err) = plugin.state.error() {
      about.push(format!("Error: {err}"));
   }
   about.join("\n")
}

/// The favorite star, and the links to an Equicord plugin's page and source.
fn link_icons(plugin: &phoenix_runtime::PluginInfo, origin: &Origin) -> Vec<LinkIcon> {
   let favorite = plugin_shelf::is_favorite(&plugin.name);
   let owned = plugin.name.clone();
   let mut icons = vec![LinkIcon {
      svg:      if favorite { STAR_FILLED } else { STAR_OUTLINED },
      tooltip:  if favorite {
         "Unfavorite plugin"
      } else {
         "Favorite plugin - pins it to the top of the plugin list"
      }
      .to_owned(),
      gold:     favorite,
      on_press: Arc::new(move || {
         if !plugin_shelf::toggle_favorite(&owned) {
            phoenix_ui_desktop::toast("Your favorites could not be saved");
         }
         refresh(&owned);
      }),
   }];
   let site = match origin.made {
      Made::Equicord => "https://equicord.org/plugins",
      Made::Vencord => "https://vencord.dev/plugins",
      Made::Elsewhere => return icons,
   };
   let Some(path) = &origin.path else {
      return icons;
   };
   let name = origin.name.as_deref().unwrap_or(&plugin.name);
   for (svg, tooltip, url) in [
      (WEBSITE, "Website", format!("{site}/{name}")),
      (
         GITHUB,
         "Source Code",
         format!("https://github.com/Equicord/Equicord/tree/main/{path}"),
      ),
   ] {
      icons.push(LinkIcon {
         svg,
         tooltip: tooltip.to_owned(),
         gold: false,
         on_press: Arc::new(move || {
            if let Err(err) = phoenix_ui_desktop::open_url(&url) {
               log::warn!("sunbird settings: open {url}: {err}");
               phoenix_ui_desktop::toast("The link could not be opened");
            }
         }),
      });
   }
   icons
}

/// Asks, then sets every setting of plugin `name` back to its default.
fn ask_reset(name: String, title: String) {
   // The page worker also handles the confirmation buttons.
   std::thread::spawn(move || {
      let answer = crate::modal::ask(
         "Reset Settings".to_owned(),
         Some(ModalSection::Text {
            title: None,
            text:  format!(
               "Are you sure you want to reset all settings for {title} to their default \
                values?\nThis action cannot be undone."
            ),
         }),
         vec![
            ChoiceOption {
               label:  "Reset".to_owned(),
               danger: true,
            },
            ChoiceOption {
               label:  "Cancel".to_owned(),
               danger: false,
            },
         ],
         Duration::from_secs(120),
      );
      if answer == 0 {
         phoenix_runtime::reset_settings(&name);
         crate::modal::refill_page_fields(&format!("sunbird-set-{name}-"));
         refresh(&name);
      }
   });
}

fn page_actions(
   plugin: &phoenix_runtime::PluginInfo,
   title: &str,
   has_settings: bool,
) -> Vec<ModalButton> {
   let mut actions = Vec::new();
   if has_settings && plugin.state.is_on() {
      let (owned, title) = (plugin.name.clone(), title.to_owned());
      actions.push(page_button("Reset", true, move || {
         ask_reset(owned.clone(), title.clone());
      }));
   }
   // A wasm plugin has no JS source to edit.
   if !phoenix_runtime::runs_wasm(&plugin.name) {
      let owned = plugin.name.clone();
      actions.push(page_button("Edit Code", false, move || {
         // Edit Code does not touch the GPUI window or app context.
         run(
            Action::EditPluginCode(owned.clone()),
            ptr::null_mut(),
            ptr::null_mut(),
         );
      }));
   }
   if !plugin.installed {
      return actions;
   }
   if plugin.state.is_on() {
      let owned = plugin.name.clone();
      actions.push(page_button("Reload", false, move || {
         phoenix_runtime::reload(&owned);
         refresh(&owned);
      }));
   }
   let name = plugin.name.clone();
   actions.push(page_button("Remove", true, move || {
      let Some((id, _)) = page_id(&name) else {
         return;
      };
      let name = name.clone();
      // The page worker also handles the confirmation buttons.
      std::thread::spawn(move || {
         let answer = crate::modal::ask(
            format!("Remove {name}?"),
            Some(ModalSection::Text {
               title: None,
               text:  "This uninstalls the plugin. If it replaced a bundled plugin, the bundled \
                       version will be restored."
                  .to_owned(),
            }),
            vec![
               ChoiceOption {
                  label:  "Remove".to_owned(),
                  danger: true,
               },
               ChoiceOption {
                  label:  "Cancel".to_owned(),
                  danger: false,
               },
            ],
            Duration::from_secs(120),
         );
         if answer != 0 {
            return;
         }
         if let Err(err) = phoenix_runtime::uninstall(&name) {
            log::warn!("sunbird settings: uninstall {name}: {err}");
            phoenix_ui_desktop::toast(&format!("Failed to remove {name}: {err}"));
            return;
         }
         crate::modal::close_page(id);
         crate::settings::refresh();
      });
   }));
   actions
}

/// Every setting, with the buttons after a `row:` notice in one row, those
/// after a `line:` notice at the end of its text's line, and the numbers of a
/// `marks:` notice over the slider after it.
fn setting_sections(
   plugin: &str,
   settings: &[phoenix_runtime::Setting],
   tree: u64,
   nodes: &[settings_pages::Nodes],
) -> Vec<ModalSection> {
   let mut sections = Vec::with_capacity(settings.len() + nodes.len());
   let mut left = (1..).zip(settings).peekable();
   let is_off = |setting: &phoenix_runtime::Setting| {
      settings_pages::look(plugin, &setting.key).off(settings)
   };
   let greyed = |section, disabled| {
      if disabled {
         ModalSection::Off(Box::new(section))
      } else {
         section
      }
   };
   while let Some((index, setting)) = left.next() {
      if settings_pages::look(plugin, &setting.key).hidden {
         continue;
      }
      let plain = matches!(setting.control, Control::Notice { danger: false });
      if plain && placed(nodes, setting).next().is_some() {
         sections.extend(placed(nodes, setting).map(nodes_section));
         continue;
      }
      if plain && setting.key.starts_with("marks:") {
         let marks = slider_marks(setting.description.as_deref().unwrap_or_default());
         let marked = left.next_if(|(_, next)| matches!(next.control, Control::Slider { .. }));
         if let Some((index, slider)) = marked {
            let node = index * themes::KEYS;
            let section = slider_section(plugin, slider, tree, node, Some(marks))
               .unwrap_or_else(|| setting_section(plugin, slider, tree, node));
            sections.push(greyed(section, is_off(slider)));
         }
         continue;
      }
      let line = setting.key.starts_with("line:");
      if !plain || !(line || setting.key.starts_with("row:")) {
         let section = setting_section(plugin, setting, tree, index * themes::KEYS);
         // What starts a card or group holds the settings after it.
         let holds = matches!(section, ModalSection::Card { .. } | ModalSection::Heading { .. });
         sections.push(greyed(section, !holds && is_off(setting)));
         continue;
      }
      let mut buttons = Vec::new();
      let mut all_off = true;
      while let Some((_, button)) =
         left.next_if(|(_, next)| matches!(next.control, Control::Button))
      {
         all_off &= is_off(button);
         buttons.push(row_button(plugin, button));
      }
      let group_off = is_off(setting) || (all_off && !buttons.is_empty());
      if line {
         let section = ModalSection::Line {
            text: setting.title.clone(),
            buttons,
         };
         sections.push(greyed(section, group_off));
      } else if !buttons.is_empty() {
         let section = ModalSection::Buttons {
            title: (!setting.title.is_empty()).then(|| setting.title.clone()),
            buttons,
         };
         sections.push(greyed(section, group_off));
      }
   }
   // One whose notice is gone goes below with those that named none.
   let stands = |nodes: &&settings_pages::Nodes| {
      !settings
         .iter()
         .any(|setting| nodes.place.as_deref() == Some(setting.key.as_str()))
   };
   sections.extend(nodes.iter().filter(stands).map(nodes_section));
   sections
}

/// The node trees that go in the place of `setting`.
fn placed<'a>(
   nodes: &'a [settings_pages::Nodes],
   setting: &'a phoenix_runtime::Setting,
) -> impl Iterator<Item = &'a settings_pages::Nodes> {
   nodes
      .iter()
      .filter(|nodes| nodes.place.as_deref() == Some(setting.key.as_str()))
}

/// A plugin's own nodes among its settings.
fn nodes_section(nodes: &settings_pages::Nodes) -> ModalSection {
   let id = nodes.id;
   ModalSection::Tree {
      label:    None,
      page:     id,
      root:     nodes.root.clone(),
      on_event: Arc::new(move |event| phoenix_runtime::wasm_page_event(id, event)),
   }
}

/// The marks named in `numbers`, like `0, 10, 20`.
fn slider_marks(numbers: &str) -> Vec<SliderMark> {
   numbers
      .split(',')
      .filter_map(|number| {
         let label = number.trim();
         let value = label
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite())?;
         Some(SliderMark {
            value,
            label: Some(label.to_owned()),
         })
      })
      .collect()
}

/// A slider setting where this build can draw one. Its title carries the
/// number it is on unless `marks` are there to read it from.
fn slider_section(
   plugin: &str,
   setting: &phoenix_runtime::Setting,
   tree: u64,
   node: u32,
   marks: Option<Vec<SliderMark>>,
) -> Option<ModalSection> {
   let Control::Slider {
      value,
      min,
      max,
      step,
   } = setting.control
   else {
      return None;
   };
   if !themes::can_slide(min, max, step) {
      return None;
   }
   let title = if marks.is_some() {
      setting.title.clone()
   } else {
      format!("{}   {value}", setting.title)
   };
   let sticks = marks.as_ref().is_some_and(|marks| !marks.is_empty())
      && settings_pages::look(plugin, &setting.key).stick;
   let mut slider = themes::slider(node, value, min, max, step, marks.unwrap_or_default());
   slider.extras.sticks = sticks;
   Some(tree_section(
      plugin,
      setting,
      tree,
      title,
      slider,
      move |text| {
         let value = text.parse::<f64>().ok()?;
         value.is_finite().then(|| {
            // A mark need not be on a step.
            Chosen::Number(if sticks {
               value.clamp(min, max)
            } else {
               themes::snap_step(value, min, max, step)
            })
         })
      },
   ))
}

/// A button in a row, whose description names its look and size, and
/// `pencil` a pencil in the place of its label.
fn row_button(plugin: &str, setting: &phoenix_runtime::Setting) -> ModalButton {
   let words = setting.description.as_deref().unwrap_or_default();
   let has = |word| words.split_whitespace().any(|found| found == word);
   let pencil = has("pencil") && gpui::supports_push_any();
   let label = if pencil { "" } else { setting.title.as_str() };
   ModalButton {
      icon: pencil.then(|| IconSpec::Svg(themes::PENCIL_SVG.to_owned())),
      size: has("medium").then_some(BtnSize::Medium),
      primary: has("primary"),
      look: [
         ("critical", BtnVariant::CriticalPrimary),
         ("positive", BtnVariant::Active),
         ("overlay", BtnVariant::OverlayPrimary),
      ]
      .into_iter()
      .find_map(|(word, look)| has(word).then_some(look)),
      ..setting_button(label, has("danger"), plugin, &setting.key)
   }
}

/// A button that presses setting `key`.
fn setting_button(label: &str, danger: bool, plugin: &str, key: &str) -> ModalButton {
   let (plugin, key) = (plugin.to_owned(), key.to_owned());
   page_button(label, danger, move || {
      #[cfg(windows)]
      if let Some(page) = visible_page(&plugin) {
         crate::shortcuts::global::allow_recording(page);
      }
      phoenix_runtime::press(&plugin, &key);
   })
}

/// A read-only field: a card's or group's title by its key, else a notice.
fn notice_section(setting: &phoenix_runtime::Setting, danger: bool, warning: bool) -> ModalSection {
   let title = setting.title.clone();
   let text = setting.description.clone().unwrap_or_default();
   if warning {
      ModalSection::Warning { title, text }
   } else if !danger && setting.key.starts_with("card:") {
      ModalSection::Card { title, text }
   } else if !danger && setting.key.starts_with("heading:") {
      ModalSection::Heading { title, text }
   } else {
      ModalSection::Notice {
         title,
         text,
         danger,
      }
   }
}

/// One setting on a plugin's modal. Each change shows the page again.
fn setting_section(
   plugin: &str,
   setting: &phoenix_runtime::Setting,
   tree: u64,
   node: u32,
) -> ModalSection {
   if let Some(section) = slider_section(plugin, setting, tree, node, None) {
      return section;
   }
   let (plugin, key) = (plugin.to_owned(), setting.key.clone());
   match &setting.control {
      Control::Switch(checked) => {
         ModalSection::Switch {
            id:          format!("sunbird-set-{plugin}-{key}"),
            label:       setting.title.clone(),
            description: setting.description.clone(),
            checked:     *checked,
            on_toggle:   Arc::new(move |on| {
               phoenix_runtime::set_setting(&plugin, &key, Chosen::Switch(on));
               refresh(&plugin);
            }),
         }
      },
      Control::Select { options, chosen } => {
         select_section(&plugin, &key, setting, options, Picked::One(chosen))
      },
      Control::Multi { options, chosen } => {
         select_section(&plugin, &key, setting, options, Picked::Many(chosen))
      },
      Control::Button => {
         let (label, description, action) = button_labels(setting);
         ModalSection::SettingAction {
            label:       label.to_owned(),
            description: description.map(str::to_owned),
            button:      setting_button(action, false, &plugin, &key),
         }
      },
      Control::Shortcut { keys, default } => shortcut_section(plugin, key, setting, keys, default),
      Control::Notice { danger } => {
         let warning = settings_pages::look(&plugin, &key).warning;
         notice_section(setting, *danger, warning)
      },
      Control::Text(value) => field_section(plugin, setting, value.clone()),
      Control::Color(value) => {
         let presets = settings_pages::look(&plugin, &key).colors();
         let picker = themes::color_among(node, value.clone(), presets);
         tree_section(
            &plugin,
            setting,
            tree,
            setting.title.clone(),
            picker,
            |text| {
               let text = text.trim();
               let digits = text.strip_prefix('#').unwrap_or(text);
               // The host checks the digits. "#123" on the way to "#123456" must not apply.
               (digits.len() == 6).then(|| Chosen::Text(format!("#{digits}")))
            },
         )
      },
      Control::Number(value) | Control::Slider { value, .. } => {
         field_section(plugin, setting, value.to_string())
      },
      Control::Secret(value) => {
         let owner = plugin.clone();
         ModalSection::Secret {
            field:       SettingField {
               plugin,
               key,
               title: setting.title.clone(),
               then: Arc::new(move || refresh(&owner)),
            },
            description: setting.description.clone(),
            set:         !value.is_empty(),
            editor:      None,
         }
      },
   }
}

/// A text or number field, also for a slider this build cannot draw.
fn field_section(
   plugin: String,
   setting: &phoenix_runtime::Setting,
   initial: String,
) -> ModalSection {
   let key = setting.key.clone();
   let numeric = !matches!(setting.control, Control::Text(_));
   let placeholder = settings_pages::look(&plugin, &key).placeholder;
   ModalSection::Field {
      id: format!("sunbird-set-{plugin}-{key}"),
      label: setting.title.clone(),
      description: setting.description.clone(),
      initial,
      placeholder: placeholder.unwrap_or_default(),
      keep_text: false,
      multiline: !numeric && setting.multiline,
      on_change: Arc::new(move |text| {
         let chosen = if numeric {
            let Ok(number) = text.trim().parse::<f64>() else {
               return;
            };
            if !number.is_finite() {
               return;
            }
            Chosen::Number(number)
         } else {
            Chosen::Text(text)
         };
         phoenix_runtime::set_setting(&plugin, &key, chosen);
      }),
   }
}

/// Slider and picker events run on the page worker. A late drag must
/// leave a newly opened page alone, even if it belongs to the same plugin.
fn tree_section(
   plugin: &str,
   setting: &phoenix_runtime::Setting,
   tree: u64,
   title: String,
   root: PageNode,
   read: impl Fn(&str) -> Option<Chosen> + Send + Sync + 'static,
) -> ModalSection {
   let (plugin, key) = (plugin.to_owned(), setting.key.clone());
   ModalSection::Tree {
      label: Some((title, setting.description.clone())),
      page: tree,
      root,
      on_event: Arc::new(move |event| {
         if let Some((_, text)) = themes::input(event, 0)
            && page_id(&plugin).is_some_and(|(_, current)| current == tree)
            && let Some(value) = read(&text)
         {
            phoenix_runtime::set_setting(&plugin, &key, value);
            refresh(&plugin);
         }
      }),
   }
}

/// The current spec has one title for the action. A two-line description
/// gives it a separate heading and explanation. Otherwise keep the original
/// title and description together (some plugins put an entire message here).
fn button_labels(setting: &phoenix_runtime::Setting) -> (&str, Option<&str>, &str) {
   let copy = setting.description.as_deref();
   if let Some((heading, body)) = copy.and_then(|text| text.split_once('\n')) {
      (heading, Some(body), &setting.title)
   } else {
      (&setting.title, copy, "Run")
   }
}

/// A definition can change after an async button press. Read it on the page
/// worker, outside the plugin's call into the host.
pub fn refresh_open() {
   if !crate::modal::is_open() {
      return;
   }
   let current = PLUGIN_PAGE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone();
   if let Some(PluginPage { id, name, tree }) = current {
      crate::modal::page_work(move || {
         if let Some(spec) = page(&name, tree) {
            crate::modal::replace_page(id, spec);
         }
      });
   }
}

/// A shortcut as Discord's keybind field: Edit Keybind records the next keys
/// pressed with Ctrl or Alt, Stop Recording gives up, and Reset goes back to
/// the default.
fn shortcut_section(
   plugin: String,
   key: String,
   setting: &phoenix_runtime::Setting,
   keys: &str,
   default: &str,
) -> ModalSection {
   let recording = RECORDING
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|(owner, held)| *owner == plugin && *held == key);
   let on_edit: crate::modal::OnPress = if recording {
      let owner = plugin.clone();
      Arc::new(move || {
         stop_recording();
         refresh(&owner);
      })
   } else {
      let (owner, held) = (plugin.clone(), key.clone());
      Arc::new(move || {
         *RECORDING.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((owner.clone(), held.clone()));
         let (recorder, held) = (owner.clone(), held.clone());
         crate::shortcuts::record(move |pressed| {
            let owner = recorder;
            // A recording left behind by a page that closed takes nothing.
            let shown = crate::modal::is_open() && page_id(&owner).is_some();
            RECORDING.lock().unwrap_or_else(PoisonError::into_inner).take();
            if shown {
               phoenix_runtime::set_setting(&owner, &held, Chosen::Text(pressed.label()));
               refresh(&owner);
            }
            shown
         });
         refresh(&owner);
      })
   };
   let on_reset: Option<crate::modal::OnPress> = (keys != default && !recording).then(|| {
      let default = default.to_owned();
      Arc::new(move || {
         phoenix_runtime::set_setting(&plugin, &key, Chosen::Text(default.clone()));
         refresh(&plugin);
      }) as crate::modal::OnPress
   });
   ModalSection::Keybind {
      label: setting.title.clone(),
      description: setting.description.clone(),
      keys: keys.to_owned(),
      recording,
      on_edit,
      on_reset,
   }
}

fn stop_recording() {
   RECORDING.lock().unwrap_or_else(PoisonError::into_inner).take();
   crate::shortcuts::stop_recording();
}

/// What a select (one value) or multiselect (any number) setting holds.
#[derive(Clone, Copy)]
enum Picked<'a> {
   One(&'a str),
   Many(&'a [String]),
}

impl Picked<'_> {
   fn has(self, value: &str) -> bool {
      match self {
         Self::One(chosen) => chosen == value,
         Self::Many(chosen) => chosen.iter().any(|picked| picked == value),
      }
   }
}

/// A select or multiselect setting as a dropdown, open while [`OPEN_SELECT`]
/// names it. A multiselect's menu stays open while options are ticked.
fn select_section(
   plugin: &str,
   key: &str,
   setting: &phoenix_runtime::Setting,
   options: &[phoenix_runtime::Choice],
   picked: Picked<'_>,
) -> ModalSection {
   let this = (plugin.to_owned(), key.to_owned());
   let (opened, open) = {
      let open = OPEN_SELECT.lock().unwrap_or_else(PoisonError::into_inner);
      (open.opened, open.select.as_ref() == Some(&this))
   };
   let look = settings_pages::look(plugin, key);
   let labels: Vec<&str> = options
      .iter()
      .filter(|option| picked.has(&option.value))
      .map(|option| option.label.as_str())
      .collect();
   let shown = match (picked, labels.as_slice()) {
      (Picked::One(_), []) if look.placeholder.is_some() => String::new(),
      (Picked::One(chosen), []) => chosen.to_owned(),
      (Picked::Many(_), []) => "None".to_owned(),
      (_, [one]) => (*one).to_owned(),
      (_, [first, second]) => format!("{first}, {second}"),
      (_, [first, rest @ ..]) => format!("{first} and {} more", rest.len()),
   };
   let many = matches!(picked, Picked::Many(_));
   let options = options
      .iter()
      .map(|option| {
         let (plugin, key, value) = (plugin.to_owned(), key.to_owned(), option.value.clone());
         // A second tick can land before the page rebuilds, so the press reads
         // what the setting holds then, and finds its option by value.
         let pick: OnPress = Arc::new(move || {
            if !many {
               let mut open = OPEN_SELECT.lock().unwrap_or_else(PoisonError::into_inner);
               if open
                  .select
                  .as_ref()
                  .is_some_and(|(owner, open_key)| *owner == plugin && *open_key == key)
               {
                  open.select = None;
               }
               drop(open);
            }
            if let Some(next) = phoenix_runtime::plugins()
               .into_iter()
               .find(|info| info.name == plugin)
               .and_then(|info| info.settings.into_iter().find(|setting| setting.key == key))
               .and_then(|setting| {
                  let (Control::Select { options, .. } | Control::Multi { options, .. }) =
                     &setting.control
                  else {
                     return None;
                  };
                  let at = options.iter().position(|choice| choice.value == value)?;
                  setting.control.pick(at)
               })
            {
               phoenix_runtime::set_setting(&plugin, &key, next);
            }
            refresh(&plugin);
         });
         (option.label.clone(), picked.has(&option.value), pick)
      })
      .collect();
   ModalSection::Select {
      id: format!("sunbird-set-{plugin}-{key}"),
      label: setting.title.clone(),
      description: setting.description.clone(),
      chosen: shown,
      open,
      menu: None,
      checks: many,
      search: look
         .search
         .then(|| look.placeholder.unwrap_or_else(|| "Select...".to_owned())),
      toggle: Arc::new(move || {
         let mut open = OPEN_SELECT.lock().unwrap_or_else(PoisonError::into_inner);
         if open.opened != opened {
            return;
         }
         open.select = if open.select.as_ref() == Some(&this) {
            None
         } else {
            Some(this.clone())
         };
         drop(open);
         refresh(&this.0);
      }),
      options,
   }
}

#[cfg(test)]
mod tests {
   use phoenix_runtime::{
      Header,
      PluginInfo,
      PluginState,
   };

   use super::{
      button_labels,
      page_actions,
      setting_section,
      setting_sections,
   };

   #[test]
   fn buttons_after_a_row_notice_share_a_row() {
      let setting = |key: &str, description: Option<&str>, control| {
         phoenix_runtime::Setting {
            key: key.into(),
            title: key.trim_start_matches("row:").into(),
            description: description.map(Into::into),
            control,
            multiline: false,
         }
      };
      let row = |key| {
         setting(key, None, phoenix_runtime::Control::Notice {
            danger: false,
         })
      };
      let button = |key, look| setting(key, look, phoenix_runtime::Control::Button);
      let settings = [
         button("before", None),
         row("row:"),
         button("import", Some("primary")),
         button("reset", Some("danger")),
         setting("on", None, phoenix_runtime::Control::Switch(true)),
         button("after", None),
         row("row:empty"),
         row("marks:nothing"),
         row("line:**a** b"),
         button("edit", Some("pencil")),
         button("remove", Some("danger")),
      ];
      let sections = setting_sections("test", &settings, 7, &[]);
      assert_eq!(sections.len(), 5);
      let super::ModalSection::Line { buttons, .. } = &sections[4] else {
         panic!("the notice makes a line");
      };
      assert_eq!(buttons.len(), 2, "both buttons are in its line");
      let super::ModalSection::Buttons { title, buttons } = &sections[1] else {
         panic!("the notice makes a row");
      };
      assert_eq!(*title, None);
      let looks = buttons
         .iter()
         .map(|button| (button.label.as_str(), button.primary, button.danger))
         .collect::<Vec<_>>();
      assert_eq!(looks, [("import", true, false), ("reset", false, true)]);
   }

   #[test]
   fn a_row_and_a_marked_slider_grey_out_too() {
      use super::ModalSection;

      let setting = |key: &str, control| {
         phoenix_runtime::Setting {
            key: key.into(),
            title: key.into(),
            description: None,
            control,
            multiline: false,
         }
      };
      let notice = |key| setting(key, phoenix_runtime::Control::Notice { danger: false });
      let button = |key| setting(key, phoenix_runtime::Control::Button);
      let settings = [
         setting("on", phoenix_runtime::Control::Switch(false)),
         notice("row:both"),
         button("one"),
         button("two"),
         notice("row:some"),
         button("three"),
         button("four"),
         notice("line:whole"),
         button("five"),
         notice("marks:level"),
         setting("level", phoenix_runtime::Control::Slider {
            value: 1.0,
            min:   0.0,
            max:   2.0,
            step:  1.0,
         }),
      ];
      let off = serde_json::json!({ "off_while": { "key": "on", "is": false } });
      let fields = ["one", "two", "three", "line:whole", "level"]
         .map(|key| (key.to_owned(), off.clone()))
         .into_iter()
         .collect::<serde_json::Map<_, _>>();
      super::settings_pages::call(&phoenix_runtime::SurfaceCall {
         plugin: "greys-out",
         area:   phoenix_runtime::Surface::SettingsPages,
         op:     "style-fields",
         args:   &serde_json::json!({ "fields": fields }).to_string(),
      })
      .expect("the looks are taken");
      let greyed = setting_sections("greys-out", &settings, 8, &[])
         .iter()
         .map(|section| matches!(section, ModalSection::Off(_)))
         .collect::<Vec<_>>();
      assert_eq!(greyed, [false, true, false, true, true]);
   }

   #[test]
   fn a_row_button_takes_its_look_and_size_from_its_words() {
      let look = |words: &str| {
         let button = super::row_button("test", &phoenix_runtime::Setting {
            key:         "go".into(),
            title:       "Go".into(),
            description: Some(words.into()),
            control:     phoenix_runtime::Control::Button,
            multiline:   false,
         });
         (
            button.look.map(|look| look as u8),
            matches!(button.size, Some(super::BtnSize::Medium)),
         )
      };
      assert_eq!(look("critical medium"), (Some(2), true));
      assert_eq!(look("positive"), (Some(4), false));
      assert_eq!(look("overlay medium"), (Some(5), true));
      assert_eq!(look("primary"), (None, false));
   }

   #[test]
   fn slider_marks_keep_their_numbers_and_skip_the_rest() {
      let marks = super::slider_marks("0, 10,x, inf, 20");
      let found = marks
         .iter()
         .map(|mark| (mark.value.to_bits(), mark.label.as_deref()))
         .collect::<Vec<_>>();
      assert_eq!(found, [
         (0.0_f32.to_bits(), Some("0")),
         (10.0_f32.to_bits(), Some("10")),
         (20.0_f32.to_bits(), Some("20")),
      ]);
   }

   #[test]
   fn a_button_can_supply_row_copy_without_changing_its_action() {
      let mut setting = phoenix_runtime::Setting {
         key:         "account".into(),
         title:       "Log in".into(),
         description: Some("Account\nNot logged in".into()),
         control:     phoenix_runtime::Control::Button,
         multiline:   false,
      };
      assert_eq!(
         button_labels(&setting),
         ("Account", Some("Not logged in"), "Log in")
      );
      setting.description = Some("Continue in Discord".into());
      assert_eq!(
         button_labels(&setting),
         ("Log in", Some("Continue in Discord"), "Run")
      );
      setting.description = None;
      assert_eq!(button_labels(&setting), ("Log in", None, "Run"));
   }

   #[test]
   fn color_falls_back_to_the_theme_field_without_a_native_picker() {
      let setting = phoenix_runtime::Setting {
         key:         "accent".into(),
         title:       "Accent".into(),
         description: Some("Highlight".into()),
         control:     phoenix_runtime::Control::Color("#123abc".into()),
         multiline:   false,
      };
      let super::ModalSection::Tree {
         label, root, page, ..
      } = setting_section("test", &setting, 7, 8)
      else {
         panic!("color needs a tree");
      };
      assert_eq!(page, 7);
      assert_eq!(label, Some(("Accent".into(), Some("Highlight".into()))));
      assert!(matches!(root.kind, phoenix_runtime::PageKind::Row { .. }));
      assert_eq!(root.children.last().unwrap().key, 9);
   }

   #[test]
   fn secrets_start_collapsed_and_only_expose_presence() {
      for value in ["", "example"] {
         let setting = phoenix_runtime::Setting {
            key:         "secret".into(),
            title:       "API key".into(),
            description: None,
            control:     phoenix_runtime::Control::Secret(value.into()),
            multiline:   false,
         };
         assert!(matches!(setting_section("test", &setting, 0, 0),
            super::ModalSection::Secret { set, editor: None, .. } if set != value.is_empty()));
      }
   }

   #[test]
   fn removal_depends_on_installation_not_on_the_switch() {
      let mut plugin = PluginInfo {
         name:        "example".to_owned(),
         state:       PluginState::On,
         installed:   true,
         header:      Header::default(),
         settings:    Vec::new(),
         permissions: Vec::new(),
      };
      let has = |plugin: &PluginInfo, label: &str| {
         page_actions(plugin, "Example", true)
            .iter()
            .any(|button| button.label == label)
      };
      assert!(has(&plugin, "Remove"));
      assert!(has(&plugin, "Reload"));
      assert!(has(&plugin, "Reset"));

      plugin.state = PluginState::Off;
      assert!(has(&plugin, "Remove"));
      assert!(!has(&plugin, "Reload"));
      assert!(!has(&plugin, "Reset"));

      plugin.installed = false;
      assert!(!has(&plugin, "Remove"));
   }
}
