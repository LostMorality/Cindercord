//! The Plugins tab, laid out as Equicord's, with the install buttons beside its
//! filters.

use std::{
   ffi::c_void,
   sync::{
      Arc,
      Mutex,
      PoisonError,
   },
   time::Duration,
};

use phoenix_runtime::{
   PluginInfo,
   plugin_shelf::{
      self,
      Made,
      Origin,
      Show,
      TAGS,
   },
};

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   DesktopCompat,
   RawDiv,
   SVG,
   UiState,
   chain,
   chrome::Theme,
   fraction,
   gpui_px,
   svg_icon,
};
use crate::{
   mana_theme,
   modal::{
      ChoiceOption,
      ModalSection,
   },
};

/// Settings' gear, for a card whose plugin or theme has settings.
pub(super) const GEAR_SVG: &str =
   "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path fill-rule=\"evenodd\" \
    d=\"M19.90 9.81 L22.64 10.17 L22.64 13.83 L19.90 14.19 L19.13 16.04 L20.82 18.23 L18.23 20.82 \
    L16.04 19.13 L14.19 19.90 L13.83 22.64 L10.17 22.64 L9.81 19.90 L7.96 19.13 L5.77 20.82 L3.18 \
    18.23 L4.87 16.04 L4.10 14.19 L1.36 13.83 L1.36 10.17 L4.10 9.81 L4.87 7.96 L3.18 5.77 L5.77 \
    3.18 L7.96 4.87 L9.81 4.10 L10.17 1.36 L13.83 1.36 L14.19 4.10 L16.04 4.87 L18.23 3.18 L20.82 \
    5.77 L19.13 7.96Z M12 8.6 A3.4 3.4 0 1 0 12 15.4 A3.4 3.4 0 1 0 12 8.6Z\"/></svg>";

/// An `i` in a ring, for a card whose plugin has only details.
const INFO_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path \
                        fill-rule=\"evenodd\" d=\"M12 2 A10 10 0 1 0 12 22 A10 10 0 1 0 12 2Z M12 \
                        3.8 A8.2 8.2 0 1 1 12 20.2 A8.2 8.2 0 1 1 12 3.8Z M10.9 10.5 H13.1 V17 \
                        H10.9Z M12 6.4 A1.35 1.35 0 1 0 12 9.1 A1.35 1.35 0 1 0 12 6.4Z\"/></svg>";

/// The tag box's search field.
const TAG_FIELD: &str = "sunbird-plugin-tags-search";
/// How tall the tags grow before they scroll.
const TAG_MENU_HEIGHT: f32 = 260.0;

/// What is typed over the open tag list, and how many times it was closed: a
/// late change from before a close must not reach the next opening.
static TAG_QUERY: Mutex<(u64, String)> = Mutex::new((0, String::new()));

/// How wide Equicord's page is.
pub(super) const WIDTH: f32 = 700.0;

/// Equicord's page: what the plugins are, how many run, the filters, then the
/// plugins themselves.
pub(super) fn render_tab(
   b: &Builder,
   mut root: RawDiv,
   plugins: &[PluginInfo],
   ui: &UiState,
   search: Option<crate::modal::PageField>,
   window: *mut c_void,
   app: *mut c_void,
) -> RawDiv {
   const COLUMN_REVERSE: u8 = 3;
   let origins = plugin_shelf::origins(plugins);
   root = b.push_div(root, management_card(b, plugins));
   if let Some(chips) = super::page::chips(b) {
      root = b.push_div(root, chips);
   }
   root = b.push_div(root, stats(b, plugins, &origins));
   root = b.push_div(root, elements_card(b));

   let (filters, query) = filters(b, ui, search, window, app);
   let listing = plugin_shelf::list(plugins, ui.filter, &ui.tags, &query);
   let cards = listing
      .plugins
      .iter()
      .map(|plugin| {
         let made = plugins
            .iter()
            .position(|held| held.name == plugin.name)
            .map_or(Made::Elsewhere, |at| origins[at].made);
         card(b, plugin, made, listing.new.contains(&plugin.name))
      })
      .collect::<Vec<_>>();
   let empty = if plugins.is_empty() {
      "Open Plugin Catalog to install plugins."
   } else if ui.filter == Show::ApiPlugins {
      "Equicord's API plugins are built into Cindercord, so there is nothing to switch."
   } else {
      "No plugins meet the search criteria."
   };
   let names = listing
      .plugins
      .iter()
      .map(|plugin| plugin.name.clone())
      .collect();
   let mut list = b.v_stack(12.0);
   list = b.push_div(list, heading(b, "Plugins", Some(enable_all(b, names))));
   list = if cards.is_empty() {
      match b.text_line(empty, b.theme.text, 14.0) {
         Some(line) => b.push_div(list, line),
         None => list,
      }
   } else {
      b.push_div(list, rows(b, cards, 16.0))
   };
   // A press beside the open tag list closes it. The list itself keeps its
   // presses from getting here.
   if ui.tags_open {
      list = b.clickable(list, Action::CloseTagMenu);
   }
   // Drawn from the last to the first, so the open tag list lies over the
   // cards under it.
   let mut body = b.v_stack(20.0);
   b.style_div(&mut body, |s| {
      s.set(s.at.flex_direction, COLUMN_REVERSE);
      s.length(s.at.size[0], fraction(1.0));
   });
   b.push_div(root, b.push_div(b.push_div(body, list), filters))
}

/// Discord's theme color `name`, or `fallback` when the theme can't be read.
fn token(name: &str, fallback: [f32; 4]) -> [f32; 4] {
   mana_theme::read_token(name).map_or(fallback, |color| mana_theme::color_to_hsla(color, None))
}

/// A bordered surface as the page's cards are.
fn surface(b: &Builder, mut div: RawDiv, pad_px: f32) -> RawDiv {
   b.style_div(&mut div, |s| {
      s.length(s.at.size[0], fraction(1.0));
      s.lengths(&s.at.padding, gpui_px(pad_px));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.hsla(
         s.at.border_color,
         token("border-subtle", Theme::alpha(b.theme.border, 0.24)),
      );
      s.solid_background(token(
         "card-background-default",
         Theme::alpha(b.theme.text, 0.03),
      ));
   });
   div
}

/// A heading over a part of the page, with any `end` at the far side.
fn heading(b: &Builder, title: &str, end: Option<RawDiv>) -> RawDiv {
   let mut head = b.h_row(12.0, true);
   if let Some(label) = b.text_line_weighted(title, b.theme.text, 16.0, Some(600.0)) {
      head = b.push_div(head, label);
   }
   match end {
      Some(end) => b.push_div(head, end),
      None => head,
   }
}

fn management_card(b: &Builder, plugins: &[PluginInfo]) -> RawDiv {
   const ALIGN_END: u8 = 3;
   let mut card = surface(b, b.v_stack(4.0), 16.0);
   let mut lines = b.v_stack(4.0);
   match (
      b.text_line_weighted("Plugin Management", b.theme.text, 16.0, Some(600.0)),
      b.text_line(
         "Press the cog wheel or info icon to get more info on a plugin",
         b.theme.text,
         14.0,
      ),
      b.text_line(
         "Plugins with a cog wheel have settings you can modify!",
         b.theme.text,
         14.0,
      ),
   ) {
      (Some(title), Some(first), Some(second)) => {
         for line in [title, first, second] {
            lines = b.push_div(lines, line);
         }
      },
      _ => {
         lines = b.push_div(
            lines,
            b.text_block(
               "Plugin Management",
               "Press the cog wheel or info icon to get more info on a plugin",
            ),
         );
      },
   }
   card = b.push_div(card, lines);
   if plugins.iter().any(|plugin| plugin.state.is_on()) {
      let mut end = chain(b.sym.div_flex, b.raw_div());
      b.style_div(&mut end, |s| {
         s.set(s.at.justify_content, 1);
         s.set(s.at.align_items, ALIGN_END);
      });
      end = b.push_button(
         end,
         "sunbird-plugins-disable-all",
         "Disable All Plugins",
         BtnVariant::CriticalPrimary,
         BtnSize::Small,
         Action::AskDisableAll,
      );
      card = b.push_div(card, end);
   }
   card
}

/// How many plugins run and exist, Equicord's and Vencord's in the first box,
/// the others in the second.
fn stats(b: &Builder, plugins: &[PluginInfo], origins: &[Origin]) -> RawDiv {
   let count = |own: bool, on: bool| {
      plugins
         .iter()
         .zip(origins)
         .filter(|(plugin, origin)| {
            !phoenix_runtime::is_api_plugin(&plugin.name)
               && (origin.made == Made::Elsewhere) == own
               && (!on || plugin.state.is_on())
         })
         .count()
   };
   let total_own = count(true, false);
   let first = [
      ("Enabled Plugins", count(false, true)),
      ("Total Plugins", count(false, false)),
   ];
   let second = [
      ("Enabled Userplugins", count(true, true)),
      ("Total Userplugins", total_own),
   ];
   let mut row = b.h_row(16.0, false);
   b.style_div(&mut row, |s| s.length(s.at.size[0], fraction(1.0)));
   row = b.push_div(row, stat_box(b, &first));
   b.push_div(
      row,
      stat_box(
         b,
         if total_own == 0 {
            &second[1..]
         } else {
            &second
         },
      ),
   )
}

fn stat_box(b: &Builder, parts: &[(&str, usize)]) -> RawDiv {
   const ALIGN_CENTER: u8 = 4;
   let mut boxed = surface(b, b.h_row(10.0, false), 12.0);
   shares(b, &mut boxed);
   for (at, (label, count)) in parts.iter().enumerate() {
      if at > 0 {
         let mut line = b.raw_div();
         b.style_div(&mut line, |s| {
            s.length(s.at.size[0], gpui_px(1.0));
            s.length(s.at.size[1], (b.size)(52.0));
            s.float(s.at.flex_shrink, 0.0);
            s.solid_background([0.0, 0.0, 0.8, 1.0]);
         });
         boxed = b.push_div(boxed, line);
      }
      let mut part = b.v_stack(4.0);
      b.style_div(&mut part, |s| s.set(s.at.align_items, ALIGN_CENTER));
      shares(b, &mut part);
      let count = count.to_string();
      match (
         b.text_line_weighted(label, b.theme.text, 16.0, Some(600.0)),
         b.text_line_weighted(&count, b.theme.text, 24.0, Some(700.0)),
      ) {
         (Some(label), Some(count)) => part = b.push_div(b.push_div(part, label), count),
         _ => part = b.push_div(part, b.text_block(label, &count)),
      }
      boxed = b.push_div(boxed, part);
   }
   boxed
}

/// Gives `div` the same share of its row as the others in it.
fn shares(b: &Builder, div: &mut RawDiv) {
   b.style_div(div, |s| {
      s.length(s.at.size[0], fraction(1.0));
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.float(s.at.flex_shrink, 1.0);
   });
}

/// Opens the window that hides plugins' buttons.
fn elements_card(b: &Builder) -> RawDiv {
   let mut card = surface(b, b.h_row(8.0, true), 16.0);
   let mut words = b.v_stack(2.0);
   match (
      b.text_line_weighted("Manage plugin UI elements", b.theme.text, 16.0, Some(600.0)),
      b.text_line(
         "Allows you to hide buttons you don't like",
         b.theme.text,
         12.0,
      ),
   ) {
      (Some(title), Some(line)) => words = b.push_div(b.push_div(words, title), line),
      _ => {
         words = b.push_div(
            words,
            b.text_block(
               "Manage plugin UI elements",
               "Allows you to hide buttons you don't like",
            ),
         );
      },
   }
   card = b.push_div(card, words);
   if let Some(svgs) = SVG.get() {
      let mut arrow = svg_icon(
         b,
         svgs,
         "icons/ChevronSmallRight.svg",
         (b.size)(24.0),
         b.theme.muted,
      );
      b.push_any(&mut card, &mut arrow);
   }
   b.clickable(card, Action::OpenUiElements)
}

/// The search box over the two filters, side by side. Returns what the box
/// holds.
fn filters(
   b: &Builder,
   ui: &UiState,
   search: Option<crate::modal::PageField>,
   window: *mut c_void,
   app: *mut c_void,
) -> (RawDiv, String) {
   const ALIGN_START: u8 = 2;
   let mut part = b.v_stack(8.0);
   part = b.push_div(part, heading(b, "Filters", Some(toolbar_actions(b))));
   let mut query = String::new();
   if let Some(mut field) = search {
      let mut wrap = b.raw_div();
      b.style_div(&mut wrap, |s| s.length(s.at.size[0], fraction(1.0)));
      if b.push_any(&mut wrap, &mut field.element) {
         part = b.push_div(part, wrap);
         query = field.text;
      }
   }
   let dropdown = super::page::Dropdown {
      label:   ui.filter.label(),
      open:    ui.filter_open,
      toggle:  Action::ToggleFilterMenu,
      options: Show::ALL
         .into_iter()
         .map(|filter| {
            (
               filter.label(),
               filter == ui.filter,
               Action::SetFilter(filter),
            )
         })
         .collect(),
   };
   let (picker, menu) = super::page::filter(b, &dropdown, fraction(1.0));
   let mut kind = b.v_stack(4.0);
   shares(b, &mut kind);
   kind = b.push_div(kind, picker);
   if let Some(menu) = menu {
      kind = b.push_div(kind, menu);
   }
   let mut row = b.h_row(10.0, false);
   b.style_div(&mut row, |s| {
      s.length(s.at.size[0], fraction(1.0));
      s.set(s.at.align_items, ALIGN_START);
   });
   row = b.push_div(b.push_div(row, kind), tag_picker(b, ui, window, app));
   (b.push_div(part, row), query)
}

/// Equicord's "Filter by Tags": a box naming the ticked tags and, while open,
/// every tag under a search field.
fn tag_picker(b: &Builder, ui: &UiState, window: *mut c_void, app: *mut c_void) -> RawDiv {
   let shown = match ui.tags.as_slice() {
      [] => "Filter by Tags".to_owned(),
      [one] => (*one).to_owned(),
      [first, rest @ ..] => format!("{first} and {} more", rest.len()),
   };
   let mut typed = TAG_QUERY.lock().unwrap_or_else(PoisonError::into_inner);
   if !ui.tags_open {
      typed.0 += 1;
      typed.1.clear();
   }
   let opening = typed.0;
   let found = crate::modal::search_select::closest_labels(&typed.1, TAGS.into_iter());
   drop(typed);
   let labels = found
      .iter()
      .map(|&at| (TAGS[at], ui.tags.contains(&TAGS[at])))
      .collect::<Vec<_>>();
   let (mut picker, menu) = b.dropdown(&shown, ui.tags_open, &labels, true, |div, at| {
      let action = at.map_or(Action::ToggleTagMenu, |at| {
         Action::ToggleTag(TAGS[found[at]])
      });
      b.clickable(div, action)
   });
   let full = |div: &mut RawDiv| b.style_div(div, |s| s.length(s.at.size[0], fraction(1.0)));
   full(&mut picker);
   b.style_div(&mut picker, |s| {
      s.length(s.at.size[1], (b.size)(40.0));
      s.hsla(
         s.at.border_color,
         token("border-subtle", Theme::alpha(b.theme.border, 0.24)),
      );
      s.solid_background(token("input-background-default", b.theme.code));
   });
   let mut column = b.v_stack(0.0);
   shares(b, &mut column);
   column = b.push_div(column, picker);
   let Some(mut menu) = menu else {
      crate::modal::forget_text_box(TAG_FIELD);
      return column;
   };
   let on_change: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |text| {
      let mut typed = TAG_QUERY.lock().unwrap_or_else(PoisonError::into_inner);
      if typed.0 != opening {
         return;
      }
      typed.1 = text;
      drop(typed);
      crate::settings::refresh();
   });
   let mut floating = b.v_stack(4.0);
   if let Some(mut field) = crate::modal::text_box(TAG_FIELD, "Search", &on_change, window, app) {
      full(&mut field);
      floating = b.push_div(floating, field);
   }
   full(&mut menu);
   let menu = crate::modal::scrollable(menu, "sunbird-plugin-tags-menu", TAG_MENU_HEIGHT);
   floating = b.push_div(floating, menu);
   b.style_div(&mut floating, |s| {
      // The search box can be see-through, and this lies over the list.
      let [hue, saturation, lightness, _] = b.theme.code;
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.solid_background([hue, saturation, lightness, 1.0]);
      s.set(s.at.position, super::POSITION_ABSOLUTE);
      s.length(s.at.inset[0], fraction(1.0));
      s.length(s.at.inset[3], gpui_px(0.0));
      s.length(s.at.size[0], fraction(1.0));
   });
   // Without this a press on a tag would press the card under it as well.
   if !crate::toolbar::block_behind(&mut floating) {
      b.style_div(&mut floating, |s| s.set(s.at.position, 0));
   }
   b.push_div(column, floating)
}

/// Turns every plugin off when the user agrees to it.
pub(super) fn ask_disable_all() {
   let names = phoenix_runtime::plugins()
      .into_iter()
      .filter(|plugin| plugin.state.is_on() && !phoenix_runtime::is_api_plugin(&plugin.name))
      .map(|plugin| plugin.name)
      .collect::<Vec<_>>();
   let count = names.len();
   // The question waits, so it runs off Discord's UI thread.
   std::thread::spawn(move || {
      let answer = crate::modal::ask(
         "Disable Plugins".to_owned(),
         Some(ModalSection::Text {
            title: None,
            text:  format!(
               "Are you sure you want to disable {count} plugins?\nThis action cannot be undone."
            ),
         }),
         vec![
            ChoiceOption {
               label:  "Disable All".to_owned(),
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
         super::set_plugins(&names, false);
      }
   });
}

/// Turns the listed plugins on, across from the list's heading.
fn enable_all(b: &Builder, names: Arc<[String]>) -> RawDiv {
   let Some(mut chip) = b.text_line_weighted("Enable All", b.theme.positive, 13.0, Some(600.0))
   else {
      return b.raw_div();
   };
   b.style_div(&mut chip, |s| {
      s.pad_xy(10.0, 3.0);
      s.lengths(&s.at.corner_radii, gpui_px(4.0));
      s.solid_background(Theme::alpha(b.theme.positive, 0.14));
   });
   b.clickable(chip, Action::EnablePlugins(names))
}

/// Shows Sunbird's plugins folder in the file manager. The opener waits for
/// its child, so it runs off Discord's UI thread.
pub fn open_folder() {
   let Some(dir) = phoenix_runtime::state().map(phoenix_runtime::State::plugins_dir) else {
      return;
   };
   std::thread::spawn(move || crate::gpui_theme::open_dir(&dir));
}

/// Copies the plugin list to the clipboard, as there is no save dialog to
/// write it with.
pub(super) fn export_list() {
   let copied = phoenix_runtime::plugin_list::export()
      .map_err(|err| err.to_string())
      .and_then(|json| phoenix_ui_desktop::copy(&json).map_err(|err| err.to_string()));
   match copied {
      Ok(()) => {
         phoenix_ui_desktop::toast(&format!(
            "Copied your plugin list, paste it into {} to share it",
            phoenix_runtime::plugin_list::FILE_NAME
         ));
      },
      Err(err) => {
         log::warn!("sunbird settings: export plugin list: {err}");
         phoenix_ui_desktop::toast(&format!("Export failed: {err}"));
      },
   }
}

/// Applies a plugin list the user picks. The picker and the import's dialog
/// both wait, so it runs off Discord's UI thread.
pub(super) fn import_list() {
   let Some(path) = phoenix_ui_desktop::pick_path(&phoenix_ui_desktop::Pick::PLUGIN_LIST) else {
      return;
   };
   let imported = std::fs::read(&path)
      .map_err(|err| err.to_string())
      .and_then(|bytes| {
         phoenix_runtime::plugin_list::import(&bytes).map_err(|err| err.to_string())
      });
   match imported {
      Ok(Some(done)) => {
         log::info!("sunbird settings: {done}");
         phoenix_ui_desktop::toast(&done.to_string());
         crate::settings::refresh();
      },
      Ok(None) => {},
      Err(err) => {
         log::warn!("sunbird settings: import plugin list: {err}");
         phoenix_ui_desktop::toast(&format!("Import failed: {err}"));
      },
   }
}

/// Icon buttons beside the filter: install, the folder and plugin lists.
fn toolbar_actions(b: &Builder) -> RawDiv {
   let tools = [
      ("LinkPlus", "Install from URL", Action::OpenInstallUrl),
      ("FileUp", "Install from File", Action::InstallFromFile),
      ("Folder", "Open Plugins Folder", Action::OpenPluginsFolder),
      ("Download", "Import Plugin List", Action::ImportPlugins),
      ("Upload", "Export Plugin List", Action::ExportPlugins),
   ];
   let mut actions = b.h_row(2.0, false);
   for (icon, label, action) in tools {
      let id = format!("sunbird-tool-{icon}");
      if let Some(mut tool) = b.tool_button(&id, icon, label, b.theme.muted, action) {
         b.push_any(&mut actions, &mut tool);
      }
   }
   actions
}

/// HSLA red for a plugin whose patch this Discord build lacks.
const BROKEN: [f32; 4] = [0.0, 0.85, 0.68, 1.0];

/// The picture of the mod a plugin is from, as Equicord's cards show it, and
/// what it says under the pointer.
const fn source(made: Made) -> (&'static str, &'static str) {
   match made {
      Made::Equicord => ("https://equicord.org/assets/favicon.png", "Equicord Plugin"),
      Made::Vencord => {
         (
            "https://equicord.org/assets/icons/vencord.png",
            "Vencord Plugin",
         )
      },
      Made::Elsewhere => {
         (
            "https://equicord.org/assets/icons/userplugin.png",
            "User Plugin",
         )
      },
   }
}

/// How wide Discord's font draws the characters from space to `~`, in
/// thousandths of the font size.
#[rustfmt::skip]
const WIDTHS: [u16; 95] = [
   262, 272, 376, 566, 516, 784, 766, 220, 289, 289, 399, 655, 208, 383, 208, 374,
   516, 516, 516, 516, 516, 516, 516, 516, 516, 516, 208, 208, 655, 655, 655, 429,
   915, 618, 549, 593, 672, 485, 468, 657, 680, 255, 342, 556, 451, 860, 717, 722,
   536, 722, 573, 509, 502, 658, 595, 895, 565, 530, 546, 289, 363, 289, 655, 398,
   257, 488, 563, 443, 564, 501, 300, 564, 542, 232, 232, 476, 232, 825, 542, 561,
   563, 564, 333, 406, 325, 542, 459, 693, 440, 464, 433, 289, 229, 289, 655,
];
/// The width of a description's line, in the same units: 314 of its 13 pixels.
const NOTE_WIDTH: u32 = 24_150;

pub fn width(text: &str) -> u32 {
   text
      .chars()
      .map(|c| {
         let known = u32::from(c)
            .checked_sub(32)
            .and_then(|at| WIDTHS.get(at as usize));
         known.map_or(1000, |width| u32::from(*width))
      })
      .sum()
}

/// `name` cut to the room a card has beside its icons and switch, 180 pixels of
/// bold 16 pixel text, with an ellipsis for what is left out.
fn one_line(name: &str) -> String {
   const ROOM: u32 = 10_450;

   if width(name) <= ROOM {
      return name.to_owned();
   }
   let mut kept = name;
   while width(kept) + width("\u{2026}") > ROOM {
      let Some((last, _)) = kept.char_indices().next_back() else {
         break;
      };
      kept = &kept[..last];
   }
   format!("{kept}\u{2026}")
}

/// `text` cut to the two lines a card shows, with an ellipsis for what is left
/// out. Discord's style has no line limit to set, so this counts the lines.
fn two_lines(text: &str) -> String {
   let mut starts = vec![0];
   let mut line = 0;
   let mut end = 0;
   for word in text.split_inclusive(' ') {
      if line > 0 && line + width(word.trim_end()) > NOTE_WIDTH {
         starts.push(end);
         line = 0;
      }
      line += width(word);
      end += word.len();
   }
   let [_, second, third, ..] = starts[..] else {
      return text.to_owned();
   };
   let mut kept = text[second..third].trim_end();
   while width(kept) + width("\u{2026}") > NOTE_WIDTH
      && let Some((rest, _)) = kept.rsplit_once(' ')
   {
      kept = rest;
   }
   format!("{}{kept}\u{2026}", &text[..second])
}

/// A plugin's card, laid out as Equicord's: the name, the picture of its mod,
/// the gear or info icon and its switch over two lines of description. A `new`
/// one says so beside its name.
fn card(b: &Builder, plugin: &PluginInfo, made: Made, new: bool) -> RawDiv {
   const NOTE_LINES: f32 = 34.0;
   const NOWRAP: u8 = 1;
   let title = phoenix_runtime::debug::shown_name(&plugin.name);
   // The modal shows the whole error; a stack trace would stretch the card.
   let desc = plugin
      .state
      .error()
      .and_then(|err| err.lines().next())
      .map_or_else(
         || plugin.header.description.clone().unwrap_or_default(),
         |err| format!("Error: {err}"),
      );
   let mut card = surface(b, b.v_stack(8.0), 12.0);
   shares(b, &mut card);

   let mut head = b.h_row(8.0, true);
   let mut names = b.h_row(8.0, false);
   shares(b, &mut names);
   if let Some(mut line) = b.text_line_weighted(&one_line(&title), b.theme.text, 16.0, Some(700.0)) {
      b.style_div(&mut line, |s| {
         s.length(s.at.min_size[0], gpui_px(0.0));
         s.float(s.at.flex_shrink, 1.0);
         s.set(s.at.white_space, NOWRAP);
         s.set(s.at.overflow_x, super::OVERFLOW_HIDDEN);
      });
      names = b.push_div(names, line);
   } else {
      names = b.push_div(names, b.text_block(&title, ""));
   }
   if new && let Some(mark) = b.chip("NEW", b.theme.danger, 0.16) {
      names = b.push_div(names, mark);
   }
   head = b.push_div(head, names);
   let mut controls = b.h_row(12.0, false);
   b.style_div(&mut controls, |s| s.float(s.at.flex_shrink, 0.0));
   let (picture, tooltip) = source(made);
   if let Some(mut picture) = super::image_any(picture, 22.0, 22.0, 0.0) {
      let mut cell = b.raw_div();
      b.style_div(&mut cell, |s| s.lengths(&s.at.size, gpui_px(22.0)));
      if b.push_any(&mut cell, &mut picture)
         && let Some(mut cell) = crate::composer::buttons::with_tooltip(
            cell,
            &format!("sunbird-plugin-source-{}", plugin.name),
            tooltip,
         )
      {
         b.push_any(&mut controls, &mut cell);
      }
   }
   let (svg, fallback, label) = if plugin.settings.is_empty() {
      (INFO_SVG, "i", "Plugin info")
   } else {
      (GEAR_SVG, "\u{2699}", "Plugin settings")
   };
   if let Some(mut icon) = b.sized_icon_button(
      &format!("sunbird-plugin-open-{}", plugin.name),
      svg,
      fallback,
      label,
      (b.theme.muted, 24.0, 0.0),
      Action::OpenPlugin(plugin.name.clone()),
   ) {
      b.push_any(&mut controls, &mut icon);
   }
   // A plugin this platform cannot run has nothing to switch.
   if plugin.state.supported() {
      let mut switch = b.switch_row(
         &format!("sunbird-plugin-{}", plugin.name),
         "",
         None,
         plugin.state.is_on(),
         Action::TogglePlugin(plugin.name.clone()),
      );
      // Discord's switch keeps room under it for a description.
      b.style_div(&mut switch, |s| s.length(s.at.padding[0], gpui_px(8.0)));
      controls = b.push_div(controls, switch);
   }
   card = b.push_div(card, b.push_div(head, controls));

   if let Some(mut note) = b.text_line(&two_lines(&desc), b.theme.text, 13.0) {
      b.style_div(&mut note, |s| {
         s.length(s.at.size[1], (b.size)(NOTE_LINES));
         s.set(s.at.overflow_y, super::OVERFLOW_HIDDEN);
      });
      card = b.push_div(card, note);
   }
   let broken = plugin.state.is_on() && !crate::holds::missing(&plugin.name).is_empty();
   let badge = if broken {
      b.chip("Broken on this Discord build", BROKEN, 0.14)
   } else {
      b.compat_badge(DesktopCompat::of(&plugin.name, &plugin.header.platform))
   };
   match badge {
      Some(badge) => {
         let row = b.push_div(b.h_row(0.0, false), badge);
         b.push_div(card, row)
      },
      None => card,
   }
}

/// A card's name, with any `mark` beside it, over its description, with
/// `badge` under them.
pub(super) fn card_text(
   b: &Builder,
   name: &str,
   mark: Option<RawDiv>,
   desc: &str,
   badge: Option<RawDiv>,
) -> RawDiv {
   let mut text = b.v_stack(6.0);
   // The styled lines need optional symbols; a build without them still names
   // the plugin and shows its description through the required text block.
   match (
      b.text_line_weighted(name, b.theme.text, 15.0, Some(600.0)),
      b.text_line(desc, b.theme.muted, 13.0),
   ) {
      (Some(title), Some(line)) => {
         let title = match mark {
            Some(mark) => b.push_div(b.push_div(b.h_row(8.0, false), title), mark),
            None => title,
         };
         text = b.push_div(text, title);
         text = b.push_div(text, line);
      },
      _ => text = b.push_div(text, b.text_block(name, desc)),
   }
   match badge {
      Some(badge) => b.push_div(text, badge),
      None => text,
   }
}

/// `title` and its count, with any `end` at the far side, over `cards`, two to
/// a row and as tall as the tallest in their row, or `empty` when there are
/// none.
pub(super) fn grid(
   b: &Builder,
   title: &str,
   cards: Vec<RawDiv>,
   empty: &str,
   end: Option<RawDiv>,
) -> RawDiv {
   let mut body = b.v_stack(10.0);
   let mut head = b.h_row(12.0, true);
   if let Some(label) = b.text_line_weighted(
      &format!("{title} ({})", cards.len()),
      b.theme.text,
      16.0,
      Some(600.0),
   ) {
      head = b.push_div(head, label);
   }
   if let Some(end) = end {
      head = b.push_div(head, end);
   }
   body = b.push_div(body, head);
   if cards.is_empty() {
      let mut message = b.card(8.0, 16.0, 8.0, 0.18);
      message = b.push_div(message, b.text_block("Nothing here", empty));
      return b.push_div(body, message);
   }
   b.push_div(body, rows(b, cards, 12.0))
}

/// `cards` two to a row, `gap_px` apart, each as tall as the one beside it.
fn rows(b: &Builder, cards: Vec<RawDiv>, gap_px: f32) -> RawDiv {
   const ALIGN_STRETCH: u8 = 6;
   let mut rows = b.v_stack(gap_px);
   let mut cards = cards.into_iter();
   while let Some(first) = cards.next() {
      let mut row = b.h_row(gap_px, false);
      b.style_div(&mut row, |s| s.set(s.at.align_items, ALIGN_STRETCH));
      row = b.push_div(row, first);
      if let Some(second) = cards.next() {
         row = b.push_div(row, second);
      } else {
         // An empty half keeps a lone last card as wide as the others.
         let mut spacer = b.raw_div();
         b.style_div(&mut spacer, |s| {
            s.length(s.at.size[0], fraction(0.5));
            s.float(s.at.flex_shrink, 0.0);
         });
         row = b.push_div(row, spacer);
      }
      rows = b.push_div(rows, row);
   }
   rows
}

/// A half-width card: `body` on the left, `controls` on the right.
pub(super) fn frame(b: &Builder, body: RawDiv, controls: RawDiv) -> RawDiv {
   const ALIGN_START: u8 = 2;
   const JUSTIFY_SPACE_BETWEEN: u8 = 6;
   let mut card = chain(b.sym.div_flex, b.raw_div());
   b.style_div(&mut card, |s| {
      s.lengths(&s.at.gap, gpui_px(12.0));
      s.set(s.at.align_items, ALIGN_START);
      s.set(s.at.justify_content, JUSTIFY_SPACE_BETWEEN);
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.lengths(&s.at.corner_radii, gpui_px(10.0));
      s.lengths(&s.at.padding, gpui_px(14.0));
      s.hsla(s.at.border_color, Theme::alpha(b.theme.border, 0.24));
      // A faint tint of the text color lifts the card off whatever the theme
      // paints behind it, where a solid surface gray clashed with dark themes.
      s.solid_background(Theme::alpha(b.theme.text, 0.03));
      s.length(s.at.size[0], fraction(0.5));
      // Flex items keep their content's width unless allowed below it, which
      // pushed the pair past the page and the text past the controls.
      s.length(s.at.min_size[0], gpui_px(0.0));
   });
   let mut body = body;
   b.style_div(&mut body, |s| {
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.float(s.at.flex_shrink, 1.0);
   });
   card = b.push_div(card, body);
   let mut controls = controls;
   b.style_div(&mut controls, |s| s.float(s.at.flex_shrink, 0.0));
   b.push_div(card, controls)
}

#[cfg(test)]
mod tests {
   use super::{
      one_line,
      two_lines,
   };

   #[test]
   fn a_long_name_ends_in_an_ellipsis() {
      assert_eq!(one_line("BulkExpressionCloner"), "BulkExpressionCloner");
      let cut = one_line("OfficialCustomTypingIndicator");
      assert!(
         cut.starts_with("OfficialCustomTyping") && cut.ends_with('\u{2026}'),
         "{cut}"
      );
   }

   #[test]
   fn a_description_past_two_lines_ends_in_an_ellipsis() {
      let fits = "Automatically updates your online status when in a voice channel.";
      assert_eq!(two_lines(fits), fits);
      let long = "Lets @time take durations like 24m or 2 hours and zoned times like UTC 02:45, \
                  0300 GMT+2 or 9am PST, and keeps the way you wrote them";
      let cut = two_lines(long);
      let kept = cut.strip_suffix('\u{2026}').expect("cut");
      assert!(
         long.starts_with(kept) && kept.contains("UTC 02:45") && !kept.ends_with(' '),
         "{cut}"
      );
   }
}
