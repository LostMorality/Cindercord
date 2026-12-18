// SPDX-License-Identifier: GPL-3.0-or-later
//! The Equicord page: Equicord's plugins with their desktop status, built on
//! the PC by `phoenix_runtime::equicord` when installed.

use std::{
   collections::{
      HashMap,
      HashSet,
   },
   fmt::Write as _,
   sync::{
      LazyLock,
      Mutex,
      MutexGuard,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_runtime::{
   PluginInfo,
   equicord::{
      self,
      Behind,
      Done,
      Entry,
      Status,
      TurnOnError,
      list,
   },
   permissions::Permission,
   uistate::{
      self,
      Activity,
      Banner,
      Change,
      Tone,
      TwoTap,
   },
};

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   Dropdown,
   GEAR_SVG,
   INFO_SVG,
   RawDiv,
   render_filters,
   render_grid,
   grid_card,
};

/// Cards drawn at once; a search narrows the rest down.
const MAX_CARDS: usize = 60;

/// Which entries the page shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Filter {
   All,
   Full,
   Partial,
   Untested,
   Unavailable,
   Installed,
}

impl Filter {
   const ALL: [Self; 6] = [
      Self::All,
      Self::Full,
      Self::Partial,
      Self::Untested,
      Self::Unavailable,
      Self::Installed,
   ];

   const fn label(self) -> &'static str {
      match self {
         Self::All => "Show All",
         Self::Full => "Full Support",
         Self::Partial => "Partial Support",
         Self::Untested => "Untested",
         Self::Unavailable => "Unavailable",
         Self::Installed => "Installed",
      }
   }

   fn keeps(self, entry: &Entry, installed: bool) -> bool {
      match self {
         Self::All => true,
         Self::Full => entry.status == Status::Full,
         Self::Partial => entry.status == Status::Partial,
         Self::Untested => entry.status == Status::Untested,
         Self::Unavailable => entry.status == Status::Unavailable,
         Self::Installed => installed,
      }
   }
}

struct State {
   filter:      Filter,
   filter_open: bool,
   banner:      Banner,
   confirm:     TwoTap,
   /// The last failure code of builds that failed for a reason of their own,
   /// by plugin, so trying again takes a second press.
   failed:      HashMap<String, &'static str>,
   /// The rights a held build asked for and the page showed, by plugin; the
   /// Allow press approves exactly these.
   asked:       HashMap<String, Vec<Permission>>,
   /// For a "renamed" failure: the old copy's plugin name, by plugin, so the
   /// next press can tell whether it is gone.
   old_copy:    HashMap<String, String>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| {
   Mutex::new(State {
      filter:      Filter::All,
      filter_open: false,
      banner:      Banner::default(),
      confirm:     TwoTap::default(),
      failed:      HashMap::new(),
      asked:       HashMap::new(),
      old_copy:    HashMap::new(),
   })
});

/// Whether this run asked for the list yet.
static ASKED: AtomicBool = AtomicBool::new(false);

fn state() -> MutexGuard<'static, State> {
   STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn activity() -> Activity {
   Activity {
      installing:   equicord::building(),
      list_loading: equicord::view().loading,
   }
}

/// Loads the list off the UI thread, then draws the page again.
fn refresh(force: bool) {
   std::thread::spawn(move || {
      equicord::refresh(force);
      crate::modal::force_redraw();
   });
}

pub(super) fn set_filter(filter: Filter) {
   let mut state = state();
   state.filter = filter;
   state.confirm.disarm();
   state.filter_open = false;
}

pub(super) fn toggle_filter_menu() {
   let mut state = state();
   state.filter_open = !state.filter_open;
}

pub(super) fn press_refresh() {
   if let Some(refusal) = uistate::refusal(Change::Refresh, activity()) {
      state().banner.say(refusal.to_owned(), Tone::Info, None);
      return;
   }
   state().banner.quiet();
   refresh(true);
}

/// The installed Equicord build of plugin `name`, if it is one.
fn installed_build(plugins: &[PluginInfo], name: &str) -> Option<PluginInfo> {
   plugins
      .iter()
      .find(|plugin| plugin.name == name && equicord::installed(&plugin.header).is_some())
      .cloned()
}

/// Whether a "bring over" run is going.
static BRINGING: AtomicBool = AtomicBool::new(false);

/// The names of the plugins switched on in the Equicord, Vencord, Equibop
/// and Vesktop settings on this PC, read once a run.
fn used_elsewhere() -> &'static HashSet<String> {
   static USED: OnceLock<HashSet<String>> = OnceLock::new();
   USED.get_or_init(|| {
      phoenix_themes::equicord::client_dirs()
         .iter()
         .flat_map(|root| phoenix_themes::equicord::enabled_plugins(root))
         .collect()
   })
}

/// The entries the user runs in an Electron mod that build here and are not
/// installed: none Equicord always runs, none known not to work, none whose
/// name another plugin already has.
fn to_bring_over(entries: &[Entry], plugins: &[PluginInfo]) -> Vec<Entry> {
   pick_used(entries, plugins, used_elsewhere())
}

/// [`to_bring_over`] for the plugin names in `used`.
fn pick_used(entries: &[Entry], plugins: &[PluginInfo], used: &HashSet<String>) -> Vec<Entry> {
   entries
      .iter()
      .filter(|entry| {
         !entry.required
            && matches!(entry.status, Status::Full | Status::Partial)
            && used.contains(&entry.name)
            && !plugins
               .iter()
               .any(|info| info.name == entry.plugin || list::is_twin(&info.name, &entry.plugin))
      })
      .cloned()
      .collect()
}

/// The "Add my plugins" press: installs every plugin [`to_bring_over`]
/// finds, one after another. One that asks for rights waits for its Allow
/// press on its card.
pub(super) fn press_bring_over() {
   if let Some(refusal) = uistate::refusal(Change::Install, activity()) {
      state().banner.say(refusal.to_owned(), Tone::Info, None);
      return;
   }
   let todo = to_bring_over(&equicord::view().entries, &phoenix_runtime::plugins());
   if todo.is_empty() || BRINGING.swap(true, Ordering::AcqRel) {
      return;
   }
   state().confirm.disarm();
   std::thread::spawn(move || {
      let total = todo.len();
      let (mut added, mut asks, mut failed) = (0, Vec::new(), Vec::new());
      for (at, entry) in todo.iter().enumerate() {
         {
            let mut state = state();
            state.banner.start(&entry.plugin, &entry.name, false);
            let line = format!(
               "Adding your plugins: {} of {total}, {}...",
               at + 1,
               entry.name
            );
            state.banner.say(line, Tone::Info, None);
         }
         crate::modal::force_redraw();
         match equicord::install(entry, false, &[]) {
            Ok(Done::Asks { rights, .. }) => {
               state().asked.insert(entry.plugin.clone(), rights);
               asks.push(entry.name.clone());
            },
            Ok(_) => added += 1,
            Err(failure) => {
               if failure.about_plugin() {
                  state().failed.insert(entry.plugin.clone(), failure.code);
               }
               failed.push(entry.name.clone());
            },
         }
      }
      let mut line = match added {
         1 => "Added 1 of your plugins.".to_owned(),
         n => format!("Added {n} of your plugins."),
      };
      if !asks.is_empty() {
         let _ = write!(
            line,
            " {} need your OK: press Allow on their cards.",
            asks.join(", ")
         );
      }
      if !failed.is_empty() {
         let _ = write!(line, " Couldn't build {}.", failed.join(", "));
      }
      let tone = if failed.is_empty() {
         Tone::Good
      } else {
         Tone::Bad
      };
      phoenix_ui_desktop::toast(&line);
      state().banner.finish(line, tone, None);
      BRINGING.store(false, Ordering::Release);
      crate::modal::force_redraw();
   });
}

/// The bring-over button's label, at most 21 characters.
fn bring_label(count: usize) -> String {
   match count {
      1 => "Add my 1 plugin".to_owned(),
      2..=999 => format!("Add my {count} plugins"),
      _ => "Add my plugins".to_owned(),
   }
}

/// The status line for a finished install that asked for nothing.
fn done_line(done: Done) -> String {
   match done {
      Done::Installed { name, on: true } => format!("Installed {name}. It's on."),
      Done::Installed { name, on: false } => {
         format!("Installed {name}. It starts off: turn it on with its switch.")
      },
      Done::Updated { name, .. } => format!("Updated {name}."),
      Done::UpToDate(name) => format!("{name} is up to date."),
      Done::Asks { .. } => unreachable!("handled above"),
   }
}

/// Install, update or "Try anyway" on `plugin`'s card.
pub(super) fn press_install(plugin: &str) {
   let view = equicord::view();
   let Some(entry) = view.entries.iter().find(|entry| entry.plugin == plugin).cloned() else {
      return;
   };
   if !entry.status.installable() {
      return;
   }
   let plugins = phoenix_runtime::plugins();
   let current = plugins.iter().find(|info| info.name == entry.plugin);
   let update = current.is_some_and(|info| equicord::installed(&info.header).is_some());
   let clash = current
      .filter(|info| !equicord::owns(&entry, Some(info)))
      .map(|info| info.shown().to_owned());
   let twin = plugins
      .iter()
      .find(|info| list::is_twin(&info.name, &entry.plugin))
      .map(|info| info.shown().to_owned());
   let approved = {
      let mut state = state();
      // The Allow press after a build showed the rights it wants. It has no
      // time limit: the card shows Allow for as long as `asked` holds them.
      let approved = state.asked.get(&entry.plugin).cloned().unwrap_or_default();
      let mut failed = state.failed.get(&entry.plugin).copied();
      if failed == Some("renamed")
         && let Some(old) = state.old_copy.get(&entry.plugin).cloned()
      {
         if let Some(info) = plugins.iter().find(|info| info.name == old) {
            let line = format!("Remove your old copy {} first, then press again.", info.shown());
            state.banner.say(line, Tone::Info, Some(&entry.plugin));
            return;
         }
         // The old copy is gone (removed on the Plugins page, say).
         state.failed.remove(&entry.plugin);
         state.old_copy.remove(&entry.plugin);
         failed = None;
      }
      let hint = if update || !approved.is_empty() {
         None
      } else {
         list::confirm_hint(clash.as_deref(), twin.as_deref(), failed, entry.status)
      };
      if let Some(hint) = hint
         && !state.confirm.press(&format!("install:{}", entry.plugin))
      {
         state.banner.say(hint, Tone::Info, Some(&entry.plugin));
         return;
      }
      state.confirm.disarm();
      if let Some(refusal) = uistate::refusal(Change::Install, activity()) {
         state.banner.say(refusal.to_owned(), Tone::Info, None);
         return;
      }
      state.asked.remove(&entry.plugin);
      state.banner.start(&entry.plugin, &entry.name, update);
      approved
   };
   std::thread::spawn(move || {
      let result = equicord::install(&entry, clash.is_some(), &approved);
      let (line, tone) = match result {
         Ok(Done::Asks { name, rights }) => {
            let line = list::rights_line(&name, &rights, update);
            state().asked.insert(entry.plugin.clone(), rights);
            (line, Tone::Info)
         },
         Ok(done) => {
            let mut after = state();
            after.failed.remove(&entry.plugin);
            after.old_copy.remove(&entry.plugin);
            drop(after);
            let line = done_line(done);
            phoenix_ui_desktop::toast(&line);
            (line, Tone::Good)
         },
         Err(failure) => {
            if failure.about_plugin() {
               let mut after = state();
               after.failed.insert(entry.plugin.clone(), failure.code);
               match &failure.old {
                  Some(old) => after.old_copy.insert(entry.plugin.clone(), old.clone()),
                  None => after.old_copy.remove(&entry.plugin),
               };
            }
            // Refused before it built: the rights the user allowed still stand.
            if matches!(failure.code, "busy" | "loading") && !approved.is_empty() {
               state().asked.insert(entry.plugin.clone(), approved.clone());
            }
            let line = if failure.old.is_some() {
               failure.message
            } else {
               list::failure_status(&entry.name, failure.code, update)
            };
            phoenix_ui_desktop::toast(&line);
            (line, Tone::Bad)
         },
      };
      state().banner.finish(line, tone, Some(&entry.plugin));
      crate::modal::force_redraw();
   });
}

/// Remove on `plugin`'s card: the first press asks, the second removes.
pub(super) fn press_remove(plugin: &str) {
   let plugins = phoenix_runtime::plugins();
   let Some(info) = installed_build(&plugins, plugin) else {
      return;
   };
   let shown = info.shown().to_owned();
   let mut state = state();
   if let Some(refusal) = uistate::refusal(Change::Remove, activity()) {
      state.banner.say(refusal.to_owned(), Tone::Info, None);
      return;
   }
   if !state.confirm.press(&format!("remove:{plugin}")) {
      state.banner.say(
         format!("Press Confirm to remove {shown}. Its settings go with it."),
         Tone::Info,
         Some(plugin),
      );
      return;
   }
   drop(state);
   let (line, tone) = match equicord::uninstall(plugin) {
      Ok(()) => (uistate::removed_message(&shown), Tone::Good),
      Err(err) => {
         log::warn!("equicord page: remove {plugin}: {err}");
         (format!("Couldn't remove {shown}: {err}"), Tone::Bad)
      },
   };
   phoenix_ui_desktop::toast(&line);
   let mut after = self::state();
   after.failed.remove(plugin);
   after.asked.remove(plugin);
   after.old_copy.remove(plugin);
   after.banner.say(line, tone, Some(plugin));
}

/// A build's switch. Turning one on that crashes on start turns it off again
/// and says so.
pub(super) fn toggle(plugin: String, on: bool) {
   std::thread::spawn(move || {
      let shown = phoenix_runtime::plugins()
         .into_iter()
         .find(|info| info.name == plugin)
         .map_or_else(|| plugin.clone(), |info| info.shown().to_owned());
      match equicord::set_enabled(&plugin, on) {
         Ok(()) => state().banner.quiet_about(&plugin),
         Err(TurnOnError::Crashed(error)) => {
            let first = error.lines().next().unwrap_or_default();
            let line = format!(
               "{shown} crashed on start, so it was turned off. Error: {}",
               list::one_line(first, 160)
            );
            phoenix_ui_desktop::toast(&format!("{shown} crashed on start and was turned off."));
            state().banner.say(line, Tone::Bad, Some(&plugin));
         },
         Err(TurnOnError::NotRunning) => {
            let line = format!("Couldn't turn {shown} on. Try again in a moment.");
            phoenix_ui_desktop::toast(&format!("Couldn't turn {shown} on."));
            state().banner.say(line, Tone::Bad, Some(&plugin));
         },
      }
      crate::modal::force_redraw();
   });
}

/// Stops Equicord builds that failed to start in this run and says which.
/// Their switches stay on, so the next launch tries them again. Called once
/// Discord is up.
pub fn turn_off_failed() {
   let failed = equicord::turn_off_failed();
   if failed.is_empty() {
      return;
   }
   let names = failed
      .iter()
      .map(|(shown, _)| shown.as_str())
      .collect::<Vec<_>>()
      .join(", ");
   phoenix_ui_desktop::toast(&format!("Stopped after a crash on start: {names}"));
   state().banner.say(
      format!(
         "Stopped for now because they crashed on start: {names}. They try again next launch, or turn them off and on."
      ),
      Tone::Bad,
      None,
   );
}

/// The Refresh button, with the "add my plugins" one before it while
/// there are plugins to bring over.
fn action_row(b: &Builder, loading: bool, bring: usize) -> RawDiv {
   let refresh_label = if loading {
      "Loading..."
   } else {
      "Refresh"
   };
   let mut actions = b.h_row(6.0, false);
   if BRINGING.load(Ordering::Acquire) {
      actions = b.push_button(
         actions,
         "sunbird-equicord-bring",
         "Adding plugins...",
         BtnVariant::Primary,
         BtnSize::Small,
         Action::EquicordBusy,
      );
   } else if bring > 0 {
      actions = b.push_button(
         actions,
         "sunbird-equicord-bring",
         &bring_label(bring),
         BtnVariant::Primary,
         BtnSize::Small,
         Action::EquicordBringOver,
      );
   }
   b.push_button(
      actions,
      "sunbird-equicord-refresh",
      refresh_label,
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::EquicordRefresh,
   )
}

/// The plugin count and source line, then the last status message.
fn push_about(
   b: &Builder,
   mut root: RawDiv,
   view: &equicord::View,
   bring: usize,
   status: Option<(String, Tone)>,
) -> RawDiv {
   let pal = crate::mana_theme::sunbird_palette();
   let muted = crate::mana_theme::color_to_hsla(pal.text_muted, None);
   let mut about = format!("{} Equicord plugins", view.entries.len());
   if let Some(tag) = &view.tag {
      about.push_str(" · release ");
      about.push_str(tag);
   }
   if view.origin == equicord::Origin::Offline {
      about.push_str(if view.loading { " · loading..." } else { " · offline copy" });
   }
   about.push_str(". Built on your PC when you install them.");
   if bring > 0 {
      let _ = write!(
         about,
         " {bring} you use in Equicord or Vencord {} added yet.",
         if bring == 1 { "isn't" } else { "aren't" }
      );
   }
   if let Some(line) = b.text_line(&about, muted, 13.0) {
      root = b.push_div(root, line);
   }
   if let Some((line, tone)) = status {
      let color = match tone {
         Tone::Info => pal.text,
         Tone::Good => pal.positive,
         Tone::Bad => pal.danger,
      };
      let color = crate::mana_theme::color_to_hsla(color, None);
      match b.text_line(&line, color, 14.0) {
         Some(line) => root = b.push_div(root, line),
         None => root = b.push_div(root, b.text_block("Equicord", &line)),
      }
   }
   root
}

/// The filters and status line, then the plugins as cards.
pub(super) fn render(
   b: &Builder,
   root: RawDiv,
   plugins: &[PluginInfo],
   search: Option<crate::modal::PageField>,
) -> RawDiv {
   if !ASKED.swap(true, Ordering::AcqRel) {
      refresh(false);
   }
   let view = equicord::view();
   let (filter, filter_open, status, armed, allow) = {
      let state = state();
      let armed_on = |what: &str| {
         view
            .entries
            .iter()
            .filter(|entry| state.confirm.is_armed(&format!("{what}:{}", entry.plugin)))
            .map(|entry| entry.plugin.clone())
            .collect::<HashSet<String>>()
      };
      (
         state.filter,
         state.filter_open,
         state.banner.status.clone(),
         armed_on("remove"),
         view
            .entries
            .iter()
            .filter(|entry| state.asked.contains_key(&entry.plugin))
            .map(|entry| entry.plugin.clone())
            .collect::<HashSet<String>>(),
      )
   };
   let building = {
      let state = state();
      state
         .banner
         .building
         .as_ref()
         .map(|building| (building.plugin.clone(), building.update))
   };

   let bring = if view.loading {
      0
   } else {
      to_bring_over(&view.entries, plugins).len()
   };
   let actions = action_row(b, view.loading, bring);
   let dropdown = Dropdown {
      label:   filter.label(),
      open:    filter_open,
      toggle:  Action::EquicordFilterMenu,
      options: Filter::ALL
         .into_iter()
         .map(|option| (option.label(), option == filter, Action::EquicordFilter(option)))
         .collect(),
   };
   let (mut root, query) = render_filters(b, root, search, &dropdown, actions);

   let pal = crate::mana_theme::sunbird_palette();
   let muted = crate::mana_theme::color_to_hsla(pal.text_muted, None);
   root = push_about(b, root, &view, bring, status);

   let builds = plugins
      .iter()
      .filter(|info| equicord::installed(&info.header).is_some())
      .map(|info| (info.name.as_str(), info))
      .collect::<HashMap<&str, &PluginInfo>>();
   let query = query.trim().to_owned();
   let mut shown = view
      .entries
      .iter()
      .filter(|entry| {
         filter.keeps(entry, builds.contains_key(entry.plugin.as_str())) && entry.matches(&query)
      })
      .collect::<Vec<&Entry>>();
   if query.is_empty() {
      shown.sort_by_key(|entry| entry.status.order());
   } else {
      shown.sort_by_key(|entry| (entry.rank(&query), entry.status.order()));
   }
   let total = shown.len();
   let cards = shown
      .into_iter()
      .take(MAX_CARDS)
      .map(|entry| {
         card(
            b,
            entry,
            builds.get(entry.plugin.as_str()).copied(),
            &view,
            building.as_ref(),
            armed.contains(&entry.plugin),
            allow.contains(&entry.plugin),
         )
      })
      .collect::<Vec<RawDiv>>();
   let root = render_grid(
      b,
      root,
      "Equicord",
      cards,
      "No Equicord plugins match the current filters.",
   );
   push_more(b, root, total, muted)
}

/// A note under the grid when more than [`MAX_CARDS`] plugins match.
fn push_more(b: &Builder, root: RawDiv, total: usize, muted: [f32; 4]) -> RawDiv {
   if total <= MAX_CARDS {
      return root;
   }
   match b.text_line(
      &format!("Showing {MAX_CARDS} of {total}. Search to find the rest."),
      muted,
      13.0,
   ) {
      Some(line) => b.push_div(root, line),
      None => root,
   }
}

/// An installed build's settings (or info) icon, and its on/off switch
/// when the plugin can run here.
fn push_build_icons(b: &Builder, mut controls: RawDiv, info: &PluginInfo, switch_id: &str) -> RawDiv {
   let (svg, fallback, label) = if info.settings.is_empty() {
      (INFO_SVG, "i", "Plugin info")
   } else {
      (GEAR_SVG, "\u{2699}", "Plugin settings")
   };
   if let Some(mut icon) = b.icon_button(
      &format!("equicord-plugin-icon-{}", info.name),
      svg,
      fallback,
      label,
      Action::OpenPlugin(info.name.clone()),
   ) {
      b.push_any(&mut controls, &mut icon);
   }
   if info.state.supported() {
      controls = b.push_div(
         controls,
         b.switch_row(
            switch_id,
            "",
            None,
            info.state.is_on(),
            Action::EquicordToggle(info.name.clone()),
         ),
      );
   }
   controls
}

/// An entry's card: badge, then its buttons, or for an installed build its
/// settings icon, switch, update and remove buttons.
fn card(
   b: &Builder,
   entry: &Entry,
   build: Option<&PluginInfo>,
   view: &equicord::View,
   building: Option<&(String, bool)>,
   remove_armed: bool,
   allow_armed: bool,
) -> RawDiv {
   let pal = crate::mana_theme::sunbird_palette();
   let tint = match entry.status {
      Status::Full => pal.positive,
      Status::Partial => pal.accent,
      Status::Untested => pal.text_muted,
      Status::Unavailable => pal.danger,
   };
   let badge = b.chip(
      entry.status.label(),
      crate::mana_theme::color_to_hsla(tint, None),
      0.16,
   );
   let mut desc = entry.subtitle();
   if let Some(error) = build
      .and_then(|info| info.state.error())
      .and_then(|error| error.lines().next())
   {
      desc.push_str(" · Error: ");
      desc.push_str(&list::one_line(error, 120));
   }
   let id = |what: &str| format!("sunbird-eq-{what}-{}", entry.plugin);
   let mut controls = b.h_row(8.0, false);
   let this_building = building.filter(|(plugin, _)| *plugin == entry.plugin);
   if let Some((_, update)) = this_building {
      controls = b.push_button(
         controls,
         &id("busy"),
         list::building_label(*update),
         BtnVariant::Secondary,
         BtnSize::Small,
         Action::EquicordBusy,
      );
   }
   match build {
      Some(info) => {
         // A build rated unavailable since cannot be rebuilt: no Update.
         if this_building.is_none()
            && entry.status.installable()
            && let Some(installed) = equicord::installed(&info.header)
            && equicord::behind(info, &installed, view) != Behind::No
         {
            controls = b.push_button(
               controls,
               &id("update"),
               if allow_armed { "Allow" } else { "Update" },
               BtnVariant::Primary,
               BtnSize::Small,
               Action::EquicordInstall(entry.plugin.clone()),
            );
         }
         if this_building.is_none() {
            controls = b.push_button(
               controls,
               &id("remove"),
               if remove_armed { "Confirm" } else { "Remove" },
               if remove_armed {
                  BtnVariant::Critical
               } else {
                  BtnVariant::Secondary
               },
               BtnSize::Small,
               Action::EquicordRemove(entry.plugin.clone()),
            );
         }
         controls = push_build_icons(b, controls, info, &id("switch"));
      },
      None if this_building.is_none() && entry.status.installable() => {
         let tested = entry.status.tested();
         controls = b.push_button(
            controls,
            &id("install"),
            if allow_armed {
               "Allow"
            } else if tested {
               "Install"
            } else {
               "Try anyway"
            },
            if tested || allow_armed {
               BtnVariant::Primary
            } else {
               BtnVariant::Secondary
            },
            BtnSize::Small,
            Action::EquicordInstall(entry.plugin.clone()),
         );
      },
      None => {},
   }
   grid_card(b, &entry.name, &desc, badge, controls)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn labels_fit() {
      for filter in Filter::ALL {
         assert!(filter.label().chars().count() <= 21, "{}", filter.label());
      }
      for label in ["Install", "Try anyway", "Update", "Remove", "Confirm", "Allow", "Refresh", "Loading..."] {
         assert!(label.chars().count() <= 21);
      }
      assert!(list::building_label(true).chars().count() <= 21);
      for count in [1, 9, 999, 1000] {
         assert!(
            bring_label(count).chars().count() <= 21,
            "{}",
            bring_label(count)
         );
      }
      assert!("Adding plugins...".chars().count() <= 21);
   }

   #[test]
   fn brings_over_only_what_builds() {
      let entries = equicord::view().entries;
      let pick = |status: Status| {
         entries
            .iter()
            .find(|entry| entry.status == status && !entry.required)
            .expect("an entry with that status")
            .name
            .clone()
      };
      let required = entries
         .iter()
         .find(|entry| entry.required)
         .map(|entry| entry.name.clone());
      let full = pick(Status::Full);
      let used: HashSet<String> = [
         full.clone(),
         pick(Status::Unavailable),
         "NotAPlugin".to_owned(),
      ]
      .into_iter()
      .chain(required)
      .collect();
      let picked: Vec<String> = pick_used(&entries, &[], &used)
         .into_iter()
         .map(|entry| entry.name)
         .collect();
      assert_eq!(picked, [full]);
      assert_eq!(pick_used(&entries, &[], &HashSet::new()), [] as [Entry; 0]);
   }

   #[test]
   fn filters_pick_by_status() {
      let entries = equicord::view().entries;
      let full = entries
         .iter()
         .filter(|entry| Filter::Full.keeps(entry, false))
         .count();
      assert_eq!(full, 4);
      let unavailable = entries
         .iter()
         .find(|entry| entry.status == Status::Unavailable)
         .expect("some are unavailable");
      assert!(!Filter::Partial.keeps(unavailable, false));
      assert!(Filter::Installed.keeps(unavailable, true));
      assert!(Filter::All.keeps(unavailable, false));
      assert!(!Filter::Untested.keeps(unavailable, false));
      let mut untested = unavailable.clone();
      untested.status = Status::Untested;
      assert!(Filter::Untested.keeps(&untested, false));
      assert!(!Filter::Full.keeps(&untested, false));
   }
}
