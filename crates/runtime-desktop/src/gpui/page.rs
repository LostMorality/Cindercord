//! The Cindercord page shell: the content column, the hero card, the tab bar,
//! and the toolbar shared by the plugins and catalog tabs.

use std::{
   collections::HashSet,
   ffi::c_void,
};

use phoenix_runtime::{
   PluginInfo,
   update,
};

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   RawAnyElement,
   RawDiv,
   SELECT_FN_VTBL,
   Tab,
   UiState,
   W_FULL,
   catalog,
   changelog,
   chrome,
   equicord_tab,
   general,
   gpui_px,
   native_select,
   plugins,
   register_action,
   themes,
};
use crate::modal::PageField;

/// Draws the whole page into `sret`, centred in Discord's settings pane.
pub(super) fn render(
   b: &Builder,
   ui: &UiState,
   all: &[PluginInfo],
   sret: *mut RawAnyElement,
   window: *mut c_void,
   app: *mut c_void,
) {
   const ALIGN_CENTER: u8 = 4;
   let mut page = b.v_stack(0.0);
   b.style_div(&mut page, |s| {
      s.length(s.at.size[0], W_FULL);
      s.set(s.at.align_items, ALIGN_CENTER);
   });
   let mut column = b.v_stack(14.0);
   b.style_div(&mut column, |s| {
      s.length(s.at.size[0], W_FULL);
      let width = if ui.tab == Tab::Plugins {
         plugins::WIDTH
      } else {
         chrome::CONTENT_WIDTH
      };
      s.length(s.at.max_size[0], gpui_px(width));
   });

   // The Plugins tab starts with Equicord's own card instead.
   if ui.tab != Tab::Plugins {
      column = b.push_div(column, hero(b, all));
   }
   if !crate::settings::has_sidebar_pages() {
      column = b.push_div(column, tabs(b, ui));
      column = b.push_div(column, b.divider());
   }

   column = match ui.tab {
      Tab::Plugins => {
         let search = crate::modal::search_field(app, window);
         // Its pictures need the app.
         super::with_app(app, || {
            plugins::render_tab(b, column, all, ui, search, window, app)
         })
      },
      Tab::Catalog => {
         let search = crate::modal::search_field(app, window);
         let installed: HashSet<String> = all.iter().map(|plugin| plugin.name.clone()).collect();
         catalog::render_tab(b, column, &installed, ui, search)
      },
      Tab::Equicord => {
         let search = crate::modal::search_field(app, window);
         equicord_tab::render(b, column, all, search)
      },
      Tab::Themes => {
         let search = crate::modal::search_field_for(app, window, "Search for a theme...");
         themes::render_tab(b, column, ui, search)
      },
      Tab::General => general::render_tab(b, column),
      Tab::Updater => b.push_div(column, general::updater_card(b)),
      Tab::Changelog => changelog::render_tab(b, column),
   };

   page = b.push_div(page, column);
   if crate::settings::take_swapped() {
      // Discord scrolls to the top as its own page changes, which it doesn't
      // here. One draw with nothing to scroll does it. The page still shows,
      // out of the one pixel.
      b.style_div(&mut page, |s| s.length(s.at.size[1], gpui_px(1.0)));
      crate::settings::refresh();
   }
   b.write_any(page, sret);
}

/// The one card above every tab: which Sunbird this is, what state it is in,
/// and the two actions that matter everywhere.
fn hero(b: &Builder, all: &[PluginInfo]) -> RawDiv {
   let total = all.len();
   let enabled = all.iter().filter(|plugin| plugin.state.is_on()).count();
   let counts = if total == 0 {
      format!("{} · No plugins installed yet", update::STAMP)
   } else {
      format!("{} · {enabled} of {total} plugins on", update::STAMP)
   };

   let mut hero = b.card(10.0, 18.0, 12.0, 0.24);
   let mut top = b.h_row(16.0, true);
   let mut names = b.v_stack(4.0);
   // The styled lines need optional symbols; a build without them still names
   // Sunbird and its version through the required text block.
   match (
      b.text_line_weighted("Cindercord", b.theme.text, 24.0, Some(600.0)),
      b.text_line(&counts, b.theme.muted, 14.0),
   ) {
      (Some(title), Some(sub)) => {
         names = b.push_div(names, title);
         names = b.push_div(names, sub);
      },
      _ => names = b.push_div(names, b.text_block("Cindercord", &counts)),
   }
   top = b.push_div(top, names);

   let mut actions = b.h_row(8.0, false);
   actions = b.push_button(
      actions,
      "sunbird-header-reload",
      "Reload All",
      BtnVariant::Secondary,
      BtnSize::Medium,
      Action::ReloadAll,
   );
   actions = b.push_button(
      actions,
      "sunbird-header-devtools",
      "DevTools",
      BtnVariant::Secondary,
      BtnSize::Medium,
      Action::OpenDevTools,
   );
   top = b.push_div(top, actions);
   hero = b.push_div(hero, top);
   match chips(b) {
      Some(chips) => b.push_div(hero, chips),
      None => hero,
   }
}

/// What is wrong or waiting. A healthy, current build has no chips.
pub(super) fn chips(b: &Builder) -> Option<RawDiv> {
   let mut chips = b.h_row(8.0, false);
   let mut shown = false;
   let failed = crate::health::snapshot().feature_failures().len();
   if failed > 0 {
      let plural = if failed == 1 { "patch" } else { "patches" };
      let label = format!("{failed} {plural} off on this Discord build");
      if let Some(chip) = b.chip(&label, b.theme.danger, 0.16) {
         chips = b.push_div(chips, chip);
         shown = true;
      }
   }
   if crate::safe_mode::reason().is_some()
      && let Some(chip) = b.chip("Safe mode: plugins off", b.theme.danger, 0.16)
   {
      chips = b.push_div(chips, chip);
      shown = true;
   }
   if let Some(found) = update::found()
      && let Some(chip) = b.chip(
         if crate::update_is_staged(&found) {
            "Restart to apply"
         } else {
            "Update available"
         },
         b.theme.positive,
         0.16,
      )
   {
      chips = b.push_div(chips, chip);
      shown = true;
   }
   shown.then_some(chips)
}

/// The tab row shown when the native sidebar cannot host Sunbird's pages.
fn tabs(b: &Builder, ui: &UiState) -> RawDiv {
   let mut bar = b.h_row(8.0, false);
   for tab in Tab::ALL.into_iter().filter(|tab| tab.shown()) {
      let variant = if ui.tab == tab {
         BtnVariant::Primary
      } else {
         BtnVariant::Secondary
      };
      bar = b.push_button(
         bar,
         tab.id(),
         tab.title(),
         variant,
         BtnSize::Small,
         Action::SetTab(tab),
      );
   }
   bar
}

/// A dropdown above the grid: its label, whether its menu shows, and each
/// option with whether it is the chosen one.
pub(super) struct Dropdown {
   pub(super) label:   &'static str,
   pub(super) open:    bool,
   pub(super) toggle:  Action,
   pub(super) options: Vec<(&'static str, bool, Action)>,
}

/// The toolbar: search, then the filter picker with `actions` beside it, and
/// Returns what the search box holds.
pub(super) fn toolbar(
   b: &Builder,
   root: RawDiv,
   search: Option<PageField>,
   dropdown: &Dropdown,
   actions: RawDiv,
) -> (RawDiv, String) {
   let mut bar = b.card(10.0, 12.0, 10.0, 0.22);
   let mut query = String::new();
   if let Some(mut field) = search {
      let mut wrap = b.raw_div();
      b.style_div(&mut wrap, |s| s.length(s.at.size[0], W_FULL));
      if b.push_any(&mut wrap, &mut field.element) {
         bar = b.push_div(bar, wrap);
         query = field.text;
      }
   }

   let (picker, menu) = filter(b, dropdown, (b.size)(190.0));
   let row = b.push_div(b.push_div(b.h_row(10.0, true), picker), actions);
   bar = b.push_div(bar, row);
   if let Some(menu) = menu {
      bar = b.push_div(bar, menu);
   }
   (b.push_div(root, bar), query)
}

/// `dropdown` as Discord's own select, `width` wide. Where this build has
/// none, a picker and, while it is open, the menu to put under it.
pub(super) fn filter(b: &Builder, dropdown: &Dropdown, width: u64) -> (RawDiv, Option<RawDiv>) {
   let names: Vec<&str> = dropdown.options.iter().map(|&(label, ..)| label).collect();
   let chosen = dropdown.options.iter().position(|&(_, chosen, _)| chosen);
   let choose = register_action(Action::Choose(
      dropdown
         .options
         .iter()
         .map(|(.., action)| action.clone())
         .collect(),
   ));
   let id = match dropdown.toggle {
      Action::ToggleCatalogFilterMenu => "sunbird-catalog-filter",
      Action::EquicordFilterMenu => "sunbird-equicord-filter",
      Action::ToggleThemeFilterMenu => "sunbird-theme-filter",
      _ => "sunbird-plugin-filter",
   };
   if b.sym.div_push_any.is_some()
      && let Some(mut select) = native_select(id, &names, chosen, &raw const SELECT_FN_VTBL, choose)
   {
      let mut wrap = b.raw_div();
      b.style_div(&mut wrap, |s| s.length(s.at.size[0], width));
      if b.push_any(&mut wrap, &mut select) {
         return (wrap, None);
      }
   }
   let labels: Vec<(&str, bool)> = dropdown
      .options
      .iter()
      .map(|&(label, chosen, _)| (label, chosen))
      .collect();
   let (mut picker, menu) = b.dropdown(dropdown.label, dropdown.open, &labels, false, |div, at| {
      let action = at.map_or_else(
         || dropdown.toggle.clone(),
         |at| dropdown.options[at].2.clone(),
      );
      b.clickable(div, action)
   });
   b.style_div(&mut picker, |s| s.length(s.at.size[0], width));
   let menu = menu.map(|mut menu| {
      b.style_div(&mut menu, |s| s.length(s.at.size[0], width));
      menu
   });
   (picker, menu)
}
