//! Saves the profile as presets and loads them back, for the main profile and
//! for servers. A port of Equicord's ProfileSets, which keeps its presets in
//! the same form, so its exported files work here and the other way round.

mod encoding;
mod preset;
mod profile;
mod view;

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use preset::{
   Parts,
   Preset,
   Section,
};
use sunbird::plugin::{
   discord::get,
   files,
   host::{
      current_user,
      now,
   },
   json::Value as Json,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Field,
      FieldKind,
      Kind,
      Slider,
      Value,
      define_page,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Choice,
      UiError,
      choose,
      current_place,
      toast,
   },
};
use sunbird_sdk::{
   SettingsPagesKind,
   SettingsPagesOp,
   Surface,
};
use view::{
   Pictures,
   View,
};

const OPEN_KEY: &str = "open";
const SIZE_KEY: &str = "avatarSize";
const DEFAULT_SIZE: f64 = 56.0;
const PAGE_ID: &str = "profile-sets";
const PART_FAILED: &str = "Part of this preset could not be applied.";
const IMPORT_FAILED: &str = "Failed to import presets. The file might be invalid.";

/// What the page is waiting on. Only one of these runs at a time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Busy {
   #[default]
   Idle,
   Saving,
   Loading,
   Applying,
}

/// A loaded preset's changes, waiting to be saved.
#[derive(Clone)]
struct Pending {
   guild: Option<u64>,
   parts: Parts,
}

#[derive(Default)]
pub struct State {
   me:          u64,
   section:     Section,
   guild:       Option<u64>,
   guilds:      Vec<(u64, String)>,
   presets:     Vec<Preset>,
   selected:    Option<usize>,
   page:        usize,
   searching:   bool,
   name:        String,
   renaming:    Option<(usize, String)>,
   last_random: Option<usize>,
   pending:     Option<Pending>,
   busy:        Busy,
   avatar_size: u32,
   pictures:    Pictures,
}

impl State {
   /// The indexes of the presets the list shows, over all its pages.
   fn found(&self) -> Vec<usize> {
      self
         .presets
         .iter()
         .enumerate()
         .filter(|(_, preset)| !self.searching || view::matches(preset, &self.name))
         .map(|(index, _)| index)
         .collect()
   }

   fn pages(&self) -> usize {
      self.found().len().div_ceil(view::PER_PAGE).max(1)
   }

   fn usable(&self) -> bool {
      self.section == Section::Main || self.guild.is_some()
   }

   /// The server whose profile this is about, or `None` for the main one.
   fn target(&self) -> Option<u64> {
      self.guild.filter(|_| self.section == Section::Server)
   }

   fn store(&self) {
      if !preset::store(self.section, self.me, &self.presets) {
         toast("Could not save your profile presets.");
      }
   }

   /// Starts over with the presets of the section shown.
   fn reload(&mut self) {
      self.presets = preset::load(self.section, self.me);
      self.selected = None;
      self.page = 0;
      self.searching = false;
      self.name.clear();
      self.renaming = None;
      self.pending = None;
   }

   fn swap(&mut self, from: usize, to: usize) {
      if from >= self.presets.len() || to >= self.presets.len() {
         return;
      }
      let preset = self.presets.remove(from);
      self.presets.insert(to, preset);
      self.selected = self.selected.map(|at| {
         if at == from {
            to
         } else if from < at && at <= to {
            at - 1
         } else if to <= at && at < from {
            at + 1
         } else {
            at
         }
      });
      self.store();
   }

   fn delete(&mut self, index: usize) {
      if index >= self.presets.len() {
         return;
      }
      self.presets.remove(index);
      self.selected = match self.selected {
         Some(at) if at == index => None,
         Some(at) if at > index => Some(at - 1),
         at => at,
      };
      self.store();
   }

   fn commit_rename(&mut self) -> bool {
      let Some((index, name)) = self.renaming.take() else {
         return false;
      };
      let name = name.trim();
      if let Some(preset) = self.presets.get_mut(index)
         && !name.is_empty()
         && preset.name != name
      {
         name.clone_into(&mut preset.name);
         self.store();
      }
      true
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
   static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
   /// Hears the sidebar page being opened for as long as it is kept.
   static OPENED: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

struct ProfileSets;

/// Draws with the page, if it is open.
fn draw(how: impl FnOnce(&mut View, &mut State) -> Result<(), UiError>) {
   let drawn = VIEW.with_borrow_mut(|view| {
      view
         .as_mut()
         .map_or(Ok(()), |view| STATE.with_borrow_mut(|state| how(view, state)))
   });
   if let Err(err) = drawn {
      write(Level::Error, &format!("could not draw the page: {}", err.name()));
   }
}

/// Draws the whole page, on a page of the list that still exists.
fn draw_all() {
   STATE.with_borrow_mut(|state| state.page = state.page.min(state.pages() - 1));
   draw(View::draw);
}

fn avatar_size() -> u32 {
   let size = match settings::get(SIZE_KEY) {
      Value::Number(size) => size,
      _ => DEFAULT_SIZE,
   };
   size.clamp(56.0, 96.0) as u32
}

/// Adds the page to the sidebar of Discord's settings, where the original has it.
fn add_page() -> Result<Listener, String> {
   let args = format!("{{\"id\":\"{PAGE_ID}\",\"title\":\"Profile Sets\",\"icon\":\"User\"}}");
   let listener = listen(
      view::OPENED,
      Surface::SettingsPages.name(),
      SettingsPagesKind::PageOpened.name(),
      "null",
   )
   .map_err(|err| err.name().to_string())?;
   call(
      Surface::SettingsPages.name(),
      SettingsPagesOp::AddPage.name(),
      &args,
   )
   .map_err(|err| err.name().to_string())?;
   Ok(listener)
}

/// Opens the settings at the page, or only the page where they can't take it.
async fn open() {
   if OPENED.with_borrow(Option::is_some) {
      let args = format!("{{\"page\":\"{PAGE_ID}\"}}");
      match call(
         Surface::SettingsPages.name(),
         SettingsPagesOp::Open.name(),
         &args,
      ) {
         Ok(_) => return,
         Err(err) => write(Level::Info, &format!("settings not opened: {}", err.name())),
      }
   }
   show().await;
}

async fn show() {
   let Some(me) = current_user() else {
      toast("Profile Sets: not signed in");
      return;
   };
   VIEW.with_borrow_mut(|view| *view = None);
   let opened = STATE.with_borrow_mut(|state| {
      if state.me != me {
         *state = State {
            me,
            ..State::default()
         };
      }
      if state.busy == Busy::Idle {
         state.reload();
      }
      state.avatar_size = avatar_size();
      View::open(state)
   });
   match opened {
      Ok(view) => VIEW.with_borrow_mut(|slot| *slot = Some(view)),
      Err(err) => {
         toast(&format!("Profile Sets: {}", err.name()));
         return;
      },
   }
   if STATE.with_borrow(|state| state.section == Section::Server) {
      read_guilds().await;
   }
}

/// Lists the servers and picks the one being looked at.
async fn read_guilds() {
   let me = STATE.with_borrow(|state| state.me);
   let mut guilds: Vec<(u64, String)> = Vec::new();
   let mut after = String::new();
   loop {
      let Ok(response) = get(format!("/users/@me/guilds?limit=200{after}")).await else {
         break;
      };
      let Some(page) = Json::parse(&response.body)
         .filter(|_| response.status == 200)
         .map(|page| page.items())
      else {
         break;
      };
      let count = page.len();
      guilds.extend(page.into_iter().filter_map(|guild| {
         let id = guild.get("id")?.text()?.parse().ok()?;
         Some((id, guild.get("name")?.text()?))
      }));
      if count < 200 {
         break;
      }
      let Some((last, _)) = guilds.last() else {
         break;
      };
      after = format!("&after={last}");
   }
   guilds.sort_by_key(|(_, name)| name.to_lowercase());
   let here = current_place().guild;
   STATE.with_borrow_mut(|state| {
      if state.me != me {
         return;
      }
      let has = |id: &u64| guilds.iter().any(|(guild, _)| guild == id);
      state.guild = state
         .guild
         .filter(has)
         .or_else(|| here.filter(has))
         .or_else(|| guilds.first().map(|(id, _)| *id));
      state.guilds = guilds;
   });
   draw_all();
}

async fn switch(section: Section) {
   let changed = STATE.with_borrow_mut(|state| {
      let changed = state.section != section && state.busy == Busy::Idle;
      if changed {
         state.section = section;
         state.reload();
      }
      changed
   });
   if !changed {
      return;
   }
   clear_name();
   draw_all();
   if section == Section::Server {
      read_guilds().await;
   }
}

fn pick_server(guild: Option<u64>) {
   let changed = STATE.with_borrow_mut(|state| {
      let changed = guild.is_some() && state.guild != guild && state.busy == Busy::Idle;
      if changed {
         state.guild = guild;
         state.reload();
      }
      changed
   });
   if changed {
      clear_name();
   }
   draw_all();
}

fn clear_name() {
   VIEW.with_borrow(|view| {
      if let Some(view) = view {
         view.set_name("");
      }
   });
}

/// Takes the page for `busy`, with the account, section and server it is for.
fn begin(busy: Busy) -> Option<(u64, Section, Option<u64>)> {
   STATE.with_borrow_mut(|state| {
      if state.busy != Busy::Idle || !state.usable() {
         return None;
      }
      state.busy = busy;
      Some((state.me, state.section, state.target()))
   })
}

/// Ends what `begin` started. `true` while the page is still about `me`, whose
/// presets a switch of accounts would otherwise write over.
fn finish(me: u64) -> bool {
   STATE.with_borrow_mut(|state| {
      let same = state.me == me;
      if same {
         state.busy = Busy::Idle;
      }
      same
   })
}

/// Saves the profile as a new preset, or over the one at `index`.
async fn save(index: Option<usize>) {
   let name = STATE.with_borrow(|state| state.name.trim().to_owned());
   if index.is_none() && name.is_empty() {
      return;
   }
   let Some((me, _, guild)) = begin(Busy::Saving) else {
      return;
   };
   draw(|view, state| view.draw_actions(state));
   let current = profile::current(me, guild).await;
   if !finish(me) {
      return;
   }
   match current {
      Ok(parts) => {
         STATE.with_borrow_mut(|state| {
            if let Some(index) = index {
               if let Some(preset) = state.presets.get_mut(index) {
                  preset.parts.merge(parts);
                  preset.timestamp = now();
               }
            } else {
               state.presets.push(Preset {
                  name,
                  timestamp: now(),
                  parts,
               });
               state.name.clear();
               state.page = state.pages() - 1;
            }
            state.store();
         });
         if index.is_none() {
            clear_name();
         }
      },
      Err(why) => {
         write(Level::Error, &format!("could not read the profile: {why}"));
         toast("Could not read your profile. Nothing was saved.");
      },
   }
   draw_all();
}

/// Loads a preset's differences to be saved, and sets its custom status.
async fn load(index: usize) {
   let preset = STATE.with_borrow(|state| state.presets.get(index).cloned());
   let Some(preset) = preset else {
      return;
   };
   let Some((me, _, guild)) = begin(Busy::Loading) else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      state.selected = Some(index);
      state.pending = None;
   });
   draw_all();
   let mut failed = None;
   let mut status_set = false;
   let changes = match profile::current(me, guild).await {
      Ok(current) => {
         // Another account's status must not get this preset's.
         if guild.is_none() && current_user() == Some(me) {
            match profile::set_status(&preset, &current).await {
               Ok(set) => status_set = set,
               Err(why) => failed = Some(why),
            }
         }
         profile::changes(&preset, &current, guild.is_some())
      },
      Err(why) => {
         failed = Some(why);
         Parts::default()
      },
   };
   if !finish(me) {
      return;
   }
   if let Some(why) = failed {
      write(Level::Error, &format!("could not apply the preset: {why}"));
      toast(PART_FAILED);
   } else if changes.is_empty() && !status_set {
      toast("Your profile already matches this preset.");
   }
   STATE.with_borrow_mut(|state| {
      state.pending = (!changes.is_empty()).then_some(Pending {
         guild,
         parts: changes,
      });
   });
   draw_all();
}

async fn apply() {
   let Some(mut pending) = STATE.with_borrow(|state| state.pending.clone()) else {
      return;
   };
   let Some((me, ..)) = begin(Busy::Applying) else {
      return;
   };
   draw(|view, state| view.draw_changes(state));
   let saved = profile::save(&mut pending.parts, pending.guild).await;
   if !finish(me) {
      return;
   }
   if let Err(why) = saved {
      write(Level::Error, &format!("could not save the profile: {why}"));
      toast(&format!("{PART_FAILED} {why}"));
   }
   STATE.with_borrow_mut(|state| {
      state.pending = (!pending.parts.is_empty()).then_some(pending);
   });
   draw_all();
}

async fn random() {
   let index = STATE.with_borrow_mut(|state| {
      let count = state.presets.len() as u64;
      if count == 0 {
         return None;
      }
      // Any of the others, which the original gets by drawing again.
      let drawn = now();
      let index = match state.last_random {
         Some(last) if count > 1 && (last as u64) < count => {
            (last as u64 + 1 + drawn % (count - 1)) % count
         },
         _ => drawn % count,
      } as usize;
      state.last_random = Some(index);
      Some(index)
   });
   if let Some(index) = index {
      load(index).await;
   }
}

async fn import() {
   let (me, section) = STATE.with_borrow(|state| (state.me, state.section));
   let file = match files::open("Import Profiles".to_owned(), vec!["json".to_owned()]).await {
      Ok(Some(file)) => file,
      Ok(None) => return,
      Err(why) => {
         write(Level::Error, &format!("could not open the file: {why}"));
         toast(IMPORT_FAILED);
         return;
      },
   };
   let Some(imported) = preset::import(file.bytes) else {
      toast(IMPORT_FAILED);
      return;
   };
   let existing = STATE.with_borrow(|state| state.presets.len());
   let mut replace = false;
   if existing > 0 {
      let choice = |label: &str, danger| {
         Choice {
            label: label.to_owned(),
            icon: None,
            danger,
         }
      };
      let picked = choose(
         Some("Import Profiles".to_owned()),
         Some(format!(
            "You have {existing} existing profiles in this section. Do you want to override them \
             or merge with imported profiles?"
         )),
         vec![
            choice("Override", false),
            choice("Merge", false),
            choice("Cancel", false),
         ],
      )
      .await;
      match picked {
         Some(0) => replace = true,
         Some(1) => {},
         _ => return,
      }
   }
   let same = STATE.with_borrow_mut(|state| {
      let same = state.me == me && state.section == section && state.busy == Busy::Idle;
      if same {
         if replace {
            state.presets.clear();
            state.selected = None;
         }
         state.presets.extend(imported);
         state.store();
      }
      same
   });
   if same {
      draw_all();
   }
}

async fn export() {
   let (section, json) =
      STATE.with_borrow(|state| (state.section, preset::list_json(&state.presets)));
   let text = Json::parse(&json).map_or(json, |json| json.to_pretty_text());
   let name = format!("profile-presets-{}-{}.json", section.name(), now());
   match files::save(name, text.into_bytes()).await {
      Ok(path) => toast(&format!("Saved to {path}")),
      Err(why) => {
         write(Level::Error, &format!("could not export the presets: {why}"));
         toast("Failed to export presets.");
      },
   }
}

fn toggle_search() {
   STATE.with_borrow_mut(|state| {
      state.searching = !state.searching;
      state.page = 0;
   });
   draw_all();
}

fn type_name(text: String) {
   let (blank, searching) = STATE.with_borrow_mut(|state| {
      let was = state.name.trim().is_empty();
      state.name = text;
      state.page = state.page.min(state.pages() - 1);
      (was != state.name.trim().is_empty(), state.searching)
   });
   if blank && !searching {
      draw(|view, state| view.draw_actions(state));
   }
   if searching {
      draw(|view, state| {
         view.draw_rows(state)?;
         view.draw_pager(state)
      });
   }
}

fn type_page(text: &str) {
   let moved = STATE.with_borrow_mut(|state| {
      let page = text.trim().parse::<usize>().ok();
      let page = page.filter(|page| (1..=state.pages()).contains(page));
      page.is_some_and(|page| {
         state.page = page - 1;
         true
      })
   });
   if moved {
      draw(|view, state| {
         view.draw_rows(state)?;
         view.draw_arrows(state)
      });
   }
}

fn turn_page(forward: bool) {
   STATE.with_borrow_mut(|state| {
      state.page = if forward {
         (state.page + 1).min(state.pages() - 1)
      } else {
         state.page.saturating_sub(1)
      };
   });
   draw(|view, state| {
      view.draw_rows(state)?;
      view.draw_arrows(state)?;
      view.set_page_number(state.page + 1);
      Ok(())
   });
}

async fn row_event(what: u32, index: usize, event: Event) {
   match (what, event) {
      (view::RENAME_TEXT, Event::Input(text)) => {
         STATE.with_borrow_mut(|state| {
            if let Some((at, name)) = &mut state.renaming
               && *at == index
            {
               *name = text;
            }
         });
      },
      (view::LOAD, Event::Press) => load(index).await,
      (view::UPDATE, Event::Press) => save(Some(index)).await,
      (_, Event::Press) => {
         STATE.with_borrow_mut(|state| {
            if state.busy != Busy::Idle {
               return;
            }
            match what {
               view::RENAME => {
                  state.renaming = state
                     .presets
                     .get(index)
                     .map(|preset| (index, preset.name.clone()));
               },
               view::MOVE_UP => state.swap(index, index.saturating_sub(1)),
               view::MOVE_DOWN => state.swap(index, index + 1),
               view::MOVE_FIRST => {
                  state.swap(index, 0);
                  state.page = 0;
               },
               view::DELETE => state.delete(index),
               _ => {},
            }
         });
         draw_all();
      },
      _ => {},
   }
}

#[sunbird_sdk::plugin(
   grants: [discord_write, http, surfaces, files],
   description: "Allows you to save and load different profile presets.",
   version: "2.0.3",
   author: "Cindercord",
   min_sunbird: "2026.12.24.1700",
   warning: "Loading a preset changes your profile; Nitro-only parts fail without Nitro",
)]
impl Plugin for ProfileSets {
   async fn init() -> Result<(), String> {
      define_page(&[
         Field {
            key:         OPEN_KEY.to_owned(),
            title:       "Open Profile Sets".to_owned(),
            description: Some("Save, load and manage your profile presets.".to_owned()),
            kind:        FieldKind::Basic(Kind::Button(None)),
         },
         Field {
            key:         format!("marks:{SIZE_KEY}"),
            title:       String::new(),
            description: Some("56,64,72,80,88,96".to_owned()),
            kind:        FieldKind::Notice(false),
         },
         Field {
            key:         SIZE_KEY.to_owned(),
            title:       "Avatar Size".to_owned(),
            description: Some("Avatar size in preset list.".to_owned()),
            kind:        FieldKind::Slider(Slider {
               default: DEFAULT_SIZE,
               min:     56.0,
               max:     96.0,
               step:    8.0,
            }),
         },
      ]);
      match add_page() {
         Ok(listener) => OPENED.with_borrow_mut(|slot| *slot = Some(listener)),
         Err(why) => write(Level::Info, &format!("no settings page ({why})")),
      }
      Ok(())
   }

   async fn setting_pressed(key: String) {
      if key == OPEN_KEY {
         open().await;
      }
   }

   async fn setting_changed(key: String, _value: Value) {
      if key == SIZE_KEY {
         STATE.with_borrow_mut(|state| state.avatar_size = avatar_size());
         draw(View::draw_rows);
      }
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      let page = Json::parse(&payload)
         .and_then(|json| json.get("id"))
         .and_then(|id| id.text());
      if tag == view::OPENED && page.as_deref() == Some(PAGE_ID) {
         show().await;
      }
   }

   async fn account_switched(_user: u64) {
      VIEW.with_borrow_mut(|view| *view = None);
      STATE.with_borrow_mut(|state| *state = State::default());
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      let (what, index) = (tag / view::ROW, (tag % view::ROW) as usize);
      // Phoenix has no event for a field losing focus, so whatever comes next
      // ends a rename, as leaving the field does in the original.
      let typing = what == view::RENAME_TEXT && matches!(event, Event::Input(_));
      if !typing && STATE.with_borrow_mut(State::commit_rename) {
         draw(View::draw_rows);
      }
      if what > 0 {
         row_event(what, index, event).await;
         return;
      }
      match (tag, event) {
         (view::PAGE, Event::Dismissed) => VIEW.with_borrow_mut(|view| *view = None),
         (view::MAIN, Event::Press) => switch(Section::Main).await,
         (view::SERVER, Event::Press) => switch(Section::Server).await,
         (view::PICK_SERVER, Event::Input(id)) => pick_server(id.parse().ok()),
         (view::NAME, Event::Input(text)) => type_name(text),
         (view::SAVE, Event::Press) => save(None).await,
         (view::SEARCH, Event::Press) => toggle_search(),
         (view::RANDOM, Event::Press) => random().await,
         (view::IMPORT, Event::Press) => import().await,
         (view::EXPORT, Event::Press) => export().await,
         (view::PREVIOUS, Event::Press) => turn_page(false),
         (view::NEXT, Event::Press) => turn_page(true),
         (view::PAGE_NUMBER, Event::Input(text)) => type_page(&text),
         (view::RESET, Event::Press) => {
            STATE.with_borrow_mut(|state| state.pending = None);
            draw(|view, state| view.draw_changes(state));
         },
         (view::APPLY, Event::Press) => apply().await,
         _ => {},
      }
   }
}
