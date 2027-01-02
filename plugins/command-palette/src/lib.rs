//! Port of Equicord's CommandPalette by justjxke.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/commandPalette

mod calc;
mod commands;
mod css;
mod data;
mod form;
mod icons;
mod look;
mod palette;
mod rank;
mod send;
mod store;

use std::{
   cell::RefCell,
   collections::BTreeMap,
};

use commands::{
   Act,
   Action,
   Page,
   ROUTES,
   Row,
   STATUSES,
   Shape,
   THEMES,
   commands,
   rows,
};
use exports::sunbird::plugin::ui_handler::Event;
use form::{
   Filled,
   Form,
};
use palette::Palette;
use store::{
   Custom,
   Kind,
   Store,
   shortcut,
};
use sunbird::plugin::{
   appearance,
   discord_write::{
      AccountStatus,
      VoiceAction,
      set_account_status,
      voice,
   },
   files,
   host::{
      now,
      sleep,
   },
   http,
   json::Value,
   log::{
      Level,
      write,
   },
   plugins::{
      all,
      set_enabled,
   },
   settings::{
      self,
      Keys,
      define_shortcuts,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      self,
      Mounted,
      Shortcut,
      add_shortcut,
      current_place,
      insert_composer,
      open_url,
      set_shortcut_repeat,
   },
};
use sunbird_sdk::{
   ComposerKind,
   ComposerOp,
   NoticesOp,
   PluginStoreOp,
   SettingsPagesOp,
   Surface,
   ToastKind,
   WindowKind,
   WindowOp,
   toast_args,
};

const OVERLAY: u32 = 1;
const OUTSIDE: u32 = 2;
const BACK: u32 = 3;
const SEARCH: u32 = 4;
const FIELD_TEXT: u32 = 5;
const FIELD_PICKER: u32 = 6;
const FIELD_WORDS: u32 = 7;
const ATTACH: u32 = 8;
const MOVED: u32 = 9;
const KEY_UP: u32 = 10;
const KEY_DOWN: u32 = 11;
const KEY_ENTER: u32 = 12;
const KEY_SECOND: u32 = 13;
const KEY_ESCAPE: u32 = 14;
const KEY_BACKSPACE: u32 = 15;
const KEY_ACTIONS: u32 = 16;
const HELD: u32 = 17;
const CSS: u32 = 18;
const CSS_TEXT: u32 = 19;
/// Each of these is the first of a range.
const ROW: u32 = 10_000;
const ACTION: u32 = 20_000;
const SUGGESTION: u32 = 30_000;
const REMOVE: u32 = 40_000;
const CHOICE: u32 = 50_000;
const HOTKEY: u32 = 60_000;
const RECORD: u32 = 70_000;
const RANGE: u32 = 10_000;

const OPEN: &str = "hotkey";
/// The two Enters taken from Discord, by the ids the host tells them with.
const ENTER: &str = "enter";
const SECOND: &str = "ctrl+enter";
/// How long after Enter a field has told what it holds.
const TYPED_MS: u32 = 60;
/// A plugin's switch flips after the call that asks for it returns.
const FLIP_MS: u32 = 150;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "closeAfterExecute",
      title = "Close After Execute",
      description = "Close the palette after running a command.",
      default = true
   )]
   close_after_execute: bool,
}

#[derive(Default)]
struct State {
   store:   Store,
   palette: Option<Palette>,
   /// Counts the pages shown, so that a slow answer only reaches its own.
   shown:   u64,
   _keys:   Vec<Mounted>,
   /// Keeps Enter from Discord while the palette is open, whatever has the
   /// cursor. `None` where the host can't.
   enter:   Option<Listener>,
   /// The commands with a hotkey, each at its hotkey's place.
   hotkeys: Vec<(String, Mounted)>,
   /// What can be pressed while a hotkey is recorded.
   combos:  Vec<(Vec<String>, Mounted)>,
   /// The channel last open in each server.
   places:  BTreeMap<u64, u64>,
   _moved:  Option<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn show_toast(text: &str, kind: ToastKind) {
   if call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(text, kind),
   )
   .is_err()
   {
      ui::toast(text);
   }
}

fn plain(key: &str) -> Shortcut {
   Shortcut {
      key:   key.to_owned(),
      ctrl:  false,
      shift: false,
      alt:   false,
   }
}

/// Runs `change` on the open palette. One that can't be drawn is closed.
fn with_palette<T>(
   change: impl FnOnce(&mut Palette, &Store) -> Result<T, ui::UiError>,
) -> Option<T> {
   let done = STATE.with_borrow_mut(|state| {
      let palette = state.palette.as_mut()?;
      Some(change(palette, &state.store))
   })?;
   match done {
      Ok(done) => Some(done),
      Err(err) => {
         write(Level::Warn, &format!("the palette: {}", err.name()));
         close();
         None
      },
   }
}

/// Asks the open palette.
fn ask<T>(question: impl FnOnce(&Palette) -> T) -> Option<T> {
   STATE.with_borrow(|state| state.palette.as_ref().map(question))
}

fn hold(tag: u32, keys: &Shortcut) -> Option<Mounted> {
   match add_shortcut(tag, keys) {
      Ok(held) => Some(held),
      Err(err) => {
         write(
            Level::Info,
            &format!("{} can't be used: {}", keys.key, err.name()),
         );
         None
      },
   }
}

/// Takes Enter and Ctrl+Enter from Discord until dropped. A shortcut without
/// Ctrl or Alt only watches its key, which would still send the message in the
/// chat box if the cursor were there.
fn hold_enter() -> Option<Listener> {
   let area = Surface::Composer.name();
   let held = listen(HELD, area, ComposerKind::Hold.name(), "null")
      .inspect_err(|err| write(Level::Warn, &format!("Enter can't be held: {}", err.name())))
      .ok()?;
   for keys in [ENTER, SECOND] {
      let args = format!(r#"{{"id":"{keys}","keys":"{keys}"}}"#);
      if let Err(err) = call(area, ComposerOp::SetHoldShortcut.name(), &args) {
         write(
            Level::Warn,
            &format!("{keys} can't be held: {}", err.name()),
         );
         return None;
      }
   }
   Some(held)
}

fn palette_keys() -> Vec<Mounted> {
   let held_enter = STATE.with_borrow(|state| state.enter.is_some());
   let ctrl = |key| {
      Shortcut {
         ctrl: true,
         ..plain(key)
      }
   };
   let keys = [
      (KEY_UP, plain("up")),
      (KEY_DOWN, plain("down")),
      (KEY_ENTER, plain("enter")),
      (KEY_SECOND, ctrl("enter")),
      (KEY_ESCAPE, plain("escape")),
      (KEY_BACKSPACE, plain("backspace")),
      (KEY_ACTIONS, ctrl("k")),
   ];
   let mut held = Vec::new();
   for (tag, keys) in keys {
      if held_enter && matches!(tag, KEY_ENTER | KEY_SECOND) {
         continue;
      }
      if let Some(key) = hold(tag, &keys) {
         if matches!(tag, KEY_UP | KEY_DOWN) {
            let _ = set_shortcut_repeat(&key, true);
         }
         held.push(key);
      }
   }
   held
}

/// Gives the palette's keys back while another window is over it.
fn drop_keys() {
   drop(STATE.with_borrow_mut(|state| (state.enter.take(), std::mem::take(&mut state._keys))));
}

/// Takes them again, if the palette is still open.
fn retake_keys() {
   if ask(|palette| palette.recording.is_none()) != Some(true) {
      return;
   }
   drop_keys();
   let enter = hold_enter();
   STATE.with_borrow_mut(|state| state.enter = enter);
   let keys = palette_keys();
   STATE.with_borrow_mut(|state| state._keys = keys);
}

/// Listens for the commands' own hotkeys.
fn hold_hotkeys() {
   drop(STATE.with_borrow_mut(|state| std::mem::take(&mut state.hotkeys)));
   let wanted = STATE.with_borrow(|state| {
      state
         .store
         .hotkeys
         .iter()
         .filter_map(|(command, keys)| Some((command.clone(), shortcut(keys)?)))
         .collect::<Vec<_>>()
   });
   let mut held = Vec::new();
   let mut taken = Vec::new();
   for (command, keys) in wanted {
      // One combination runs one command.
      let combo = (keys.key.clone(), keys.ctrl, keys.shift, keys.alt);
      if taken.contains(&combo) {
         continue;
      }
      taken.push(combo);
      if let Some(key) = hold(HOTKEY + held.len() as u32, &keys) {
         held.push((command, key));
      }
   }
   STATE.with_borrow_mut(|state| state.hotkeys = held);
}

fn close() {
   let recording = STATE.with_borrow(|state| !state.combos.is_empty());
   let old = STATE.with_borrow_mut(|state| {
      state.shown += 1;
      (
         state.palette.take(),
         state.enter.take(),
         std::mem::take(&mut state._keys),
         std::mem::take(&mut state.combos),
      )
   });
   drop(old);
   if recording {
      hold_hotkeys();
   }
}

async fn open(page: Option<Page>) {
   close();
   let enter = hold_enter();
   STATE.with_borrow_mut(|state| state.enter = enter);
   let opened = STATE.with_borrow(|state| Palette::open(&state.store, page.is_some()));
   match opened {
      Ok(palette) => {
         let keys = palette_keys();
         STATE.with_borrow_mut(|state| {
            state.palette = Some(palette);
            state._keys = keys;
         });
         if let Some(page) = page {
            push(page).await;
         }
      },
      Err(err) => {
         close();
         write(Level::Warn, &format!("no palette: {}", err.name()));
      },
   }
}

/// Marks that another page shows from now on.
fn turn() -> u64 {
   STATE.with_borrow_mut(|state| {
      state.shown += 1;
      state.shown
   })
}

fn still(shown: u64) -> bool {
   STATE.with_borrow(|state| state.shown == shown && state.palette.is_some())
}

async fn push(page: Page) {
   let shown = turn();
   let (items, form) = match page.shape() {
      Shape::List => (rows(&page).await, None),
      Shape::Form => {
         let alias = match &page {
            Page::Alias { command, .. } => {
               STATE.with_borrow(|state| state.store.aliases.get(command).cloned())
            },
            _ => None,
         };
         (
            Vec::new(),
            Form::open(&page, alias.unwrap_or_default()).await,
         )
      },
      Shape::Detail => (Vec::new(), None),
   };
   if still(shown) {
      with_palette(|palette, store| palette.push(page, items, form, store));
   }
}

async fn pop() {
   let Some(depth) = ask(|palette| palette.pages.len()) else {
      return;
   };
   let shown = turn();
   let before = ask(|palette| {
      depth
         .checked_sub(2)
         .and_then(|at| palette.pages.get(at).cloned())
   })
   .flatten();
   let items = match &before {
      Some(page) => rows(page).await,
      None => Vec::new(),
   };
   if still(shown) {
      with_palette(|palette, store| palette.pop(items, store));
   }
}

/// Reads the page's rows again.
async fn reread() {
   let shown = STATE.with_borrow(|state| state.shown);
   let page = ask(|palette| {
      palette
         .page()
         .filter(|page| page.shape() == Shape::List)
         .cloned()
   });
   let items: Vec<Row> = match page.flatten() {
      Some(page) => rows(&page).await,
      None => Vec::new(),
   };
   if still(shown) {
      with_palette(|palette, store| palette.replace(items, store));
   }
}

async fn back_or_close() {
   if ask(|palette| palette.page().is_some()) == Some(true) {
      pop().await;
   } else {
      close();
   }
}

fn go(guild: Option<u64>, channel: u64) {
   let guild = guild.map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
   follow(&format!("discord://-/channels/{guild}/{channel}"));
}

fn follow(url: &str) {
   if let Err(err) = open_url(url) {
      write(Level::Warn, &format!("opening a link: {}", err.name()));
   }
}

async fn go_to_server(guild: u64) {
   let last = STATE.with_borrow(|state| state.places.get(&guild).copied());
   let channels = data::channels(guild).await;
   let channel = last
      .filter(|last| channels.iter().any(|channel| channel.id == *last))
      .or_else(|| channels.first().map(|channel| channel.id));
   match channel {
      Some(channel) => go(Some(guild), channel),
      None => write(Level::Warn, "the server has no channel to open"),
   }
}

fn open_route(index: usize) {
   let route = &ROUTES[index];
   let page = route.tab.map_or_else(
      || format!(r#"{{"discord":"{}"}}"#, route.route),
      |tab| format!(r#"{{"tab":"{tab}"}}"#),
   );
   let opened = call(
      Surface::SettingsPages.name(),
      SettingsPagesOp::Open.name(),
      &page,
   );
   if opened.is_err() {
      show_toast(
         &format!("Unable to open {}.", route.label),
         ToastKind::Critical,
      );
   }
}

async fn toggle_plugin(name: &str) {
   let Some(plugin) = all().into_iter().find(|plugin| plugin.name == name) else {
      return;
   };
   let on = !plugin.enabled;
   let shown = plugin.display_name.unwrap_or(plugin.name);
   if set_enabled(name, on).is_ok() {
      let state = if on { "enabled" } else { "disabled" };
      show_toast(&format!("{shown} {state}."), ToastKind::Success);
      sleep(FLIP_MS).await;
   } else {
      let doing = if on { "starting" } else { "stopping" };
      show_toast(
         &format!("Error while {doing} {shown}."),
         ToastKind::Critical,
      );
   }
   reread().await;
}

fn run_custom(custom: &Custom) {
   match custom.kind {
      Kind::Url => {
         let opened = if custom.value.starts_with("http:") || custom.value.starts_with("https:") {
            http::open_url(&custom.value).map_err(|err| format!("{err:?}"))
         } else {
            open_url(&custom.value).map_err(|err| err.name().to_owned())
         };
         if let Err(err) = opened {
            write(Level::Warn, &format!("opening a link: {err}"));
         }
      },
      Kind::Settings => {
         if let Some(index) = ROUTES.iter().position(|route| route.route == custom.value) {
            open_route(index);
         } else {
            show_toast(
               "Unable to open that settings page.",
               ToastKind::Critical,
            );
         }
      },
      Kind::Message => {
         if let Err(err) = insert_composer(&custom.value) {
            write(Level::Warn, &format!("the message box: {}", err.name()));
         }
      },
   }
}

fn told(done: Result<(), String>) {
   if let Err(err) = done {
      write(Level::Warn, &err);
   }
}

/// Goes on to the theme after the one Discord has now.
fn toggle_theme() {
   let area = Surface::Window.name();
   let now = call(area, WindowOp::Theme.name(), "{}").unwrap_or_default();
   let next = THEMES
      .iter()
      .position(|(name, _)| now == name.to_json())
      .map_or(0, |at| (at + 1) % THEMES.len());
   let (name, label) = THEMES[next];
   let args = format!(r#"{{"theme":{}}}"#, name.to_json());
   match call(area, WindowOp::SetTheme.name(), &args) {
      Ok(_) => show_toast(&format!("Theme set to {label}."), ToastKind::Success),
      Err(err) => write(Level::Warn, &format!("the theme can't be set: {err:?}")),
   }
}

/// Does what the user picked.
async fn act(act: Act) {
   match act {
      Act::Open(page) => push(page).await,
      Act::Server(guild) => go_to_server(guild).await,
      Act::Channel(channel) => go(current_place().guild, channel),
      Act::Dm(user) => {
         if let Some(channel) = send::dm_with(user).await {
            go(None, channel);
         }
      },
      Act::Route(index) => open_route(index),
      Act::Mute => told(voice(VoiceAction::ToggleMute).await),
      Act::Deafen => told(voice(VoiceAction::ToggleDeafen).await),
      Act::Status(index) => {
         let status = [
            AccountStatus::Online,
            AccountStatus::Idle,
            AccountStatus::DoNotDisturb,
            AccountStatus::Invisible,
         ][index];
         match set_account_status(status).await {
            Ok(()) => {
               show_toast(
                  &format!("Status set to {}.", STATUSES[index].1),
                  ToastKind::Success,
               );
            },
            Err(err) => write(Level::Warn, &err),
         }
      },
      Act::Home => {
         let _ = ui::open_url("discord://-/channels/@me");
      },
      Act::Theme => toggle_theme(),
      Act::QuickCss => css::open(),
      Act::Restart => {
         if let Err(err) = appearance::restart() {
            write(Level::Warn, &format!("no restart: {err:?}"));
         }
      },
      Act::TogglePlugin(name) => toggle_plugin(&name).await,
      Act::PluginSettings(name) => {
         let args = format!(r#"{{"plugin":{}}}"#, name.to_json());
         if call(
            Surface::PluginStore.name(),
            PluginStoreOp::OpenSettings.name(),
            &args,
         )
         .is_err()
         {
            write(Level::Warn, "the plugin's settings can't be opened");
         }
      },
      Act::Run(custom) => run_custom(&custom),
      Act::Delete(id) => {
         STATE.with_borrow_mut(|state| {
            state.store.custom.retain(|custom| custom.id != id);
            state.store.save_custom();
         });
         show_toast("Command deleted.", ToastKind::Success);
         with_palette(Palette::refresh);
      },
      Act::Copy(text, done) => {
         ui::copy(&text);
         show_toast(done, ToastKind::Success);
      },
      Act::Pin(command) => {
         STATE.with_borrow_mut(|state| state.store.toggle_pin(&command));
         with_palette(Palette::refresh);
      },
      Act::Record(command) => record(command),
   }
}

async fn run((action, command): (Action, Option<String>)) {
   if let Some(command) = &command {
      STATE.with_borrow_mut(|state| state.store.record_use(command));
   }
   if !action.keep && Options::load().close_after_execute {
      // First, so that what opens isn't left under it.
      close();
   } else {
      with_palette(|palette, store| {
         palette.close_actions();
         palette.refresh(store)
      });
   }
   act(action.act).await;
}

/// Runs `command` from its hotkey, with the palette closed.
async fn run_hotkey(command: &str) {
   let found = STATE.with_borrow(|state| {
      commands(&state.store)
         .into_iter()
         .find(|known| known.id == command)
         .and_then(|known| known.act().cloned())
   });
   let Some(found) = found else {
      return;
   };
   STATE.with_borrow_mut(|state| state.store.record_use(command));
   match found {
      Act::Open(page) => open(Some(page)).await,
      other => act(other).await,
   }
}

/// The combinations a hotkey can be, each with Ctrl or Alt.
fn combos() -> Vec<Vec<String>> {
   let named = [
      "space", "tab", "enter", "delete", "insert", "home", "end", "pageup", "pagedown", "up",
      "down", "left", "right",
   ];
   let mut keys = ('a'..='z')
      .chain('0'..='9')
      .chain("-=[];',./\\`".chars())
      .map(String::from)
      .collect::<Vec<_>>();
   keys.extend((1..=12).map(|number| format!("f{number}")));
   keys.extend(named.map(str::to_owned));
   let mut all = Vec::new();
   for held in [
      &["ctrl"][..],
      &["ctrl", "shift"],
      &["ctrl", "alt"],
      &["ctrl", "alt", "shift"],
      &["alt"],
      &["alt", "shift"],
   ] {
      for key in &keys {
         let mut combo = held
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>();
         combo.push(key.clone());
         all.push(combo);
      }
   }
   all
}

/// Has the next combination pressed become `command`'s hotkey.
fn record(command: String) {
   // The hotkeys there are and the palette's own can be picked too.
   drop(STATE.with_borrow_mut(|state| {
      (
         std::mem::take(&mut state.hotkeys),
         std::mem::take(&mut state._keys),
      )
   }));
   let mut held = Vec::new();
   for combo in combos() {
      if let Some(keys) = shortcut(&combo)
         && let Ok(key) = add_shortcut(RECORD + held.len() as u32, &keys)
      {
         held.push((combo, key));
      }
   }
   let keys = [
      (KEY_ESCAPE, plain("escape")),
      (KEY_BACKSPACE, plain("backspace")),
   ]
   .into_iter()
   .filter_map(|(tag, keys)| hold(tag, &keys))
   .collect();
   STATE.with_borrow_mut(|state| {
      state.combos = held;
      state._keys = keys;
   });
   with_palette(|palette, _| {
      palette.recording = Some(command);
      palette.draw()
   });
}

/// Ends the recording, with `keys` as the hotkey, none to clear it, or as it
/// was without `keys`.
fn recorded(keys: Option<Option<Vec<String>>>) {
   let Some(Some(command)) = STATE.with_borrow_mut(|state| {
      state
         .palette
         .as_mut()
         .map(|palette| palette.recording.take())
   }) else {
      return;
   };
   drop(STATE.with_borrow_mut(|state| {
      (
         std::mem::take(&mut state.combos),
         std::mem::take(&mut state._keys),
      )
   }));
   if let Some(keys) = keys {
      STATE.with_borrow_mut(|state| state.store.set_hotkey(&command, keys));
   }
   hold_hotkeys();
   let keys = palette_keys();
   STATE.with_borrow_mut(|state| state._keys = keys);
   with_palette(Palette::refresh);
}

fn with_form<T>(change: impl FnOnce(&mut Form) -> Result<T, ui::UiError>) -> Option<T> {
   with_palette(|palette, _| palette.form.as_mut().map(change).transpose()).flatten()
}

async fn submit() {
   let shown = STATE.with_borrow(|state| state.shown);
   let filled = with_form(|form| {
      if form.busy {
         return Ok(None);
      }
      match form.fill() {
         Ok(filled) => {
            form.busy = true;
            form.fail(None)?;
            Ok(Some(filled))
         },
         Err(error) => {
            form.fail(Some(error))?;
            Ok(None)
         },
      }
   });
   match filled.flatten() {
      None => {},
      Some(Filled::Alias(command, alias)) => {
         STATE.with_borrow_mut(|state| state.store.set_alias(&command, &alias));
         pop().await;
      },
      Some(Filled::Custom(existing, name, kind, value)) => {
         let done = if existing.is_some() {
            "Command saved."
         } else {
            "Command created."
         };
         STATE.with_borrow_mut(|state| {
            let store = &mut state.store;
            let custom = Custom {
               id: existing.unwrap_or_else(|| now().to_string()),
               name,
               kind,
               value,
            };
            match store.custom.iter_mut().find(|known| known.id == custom.id) {
               Some(known) => *known = custom,
               None => store.custom.push(custom),
            }
            store.save_custom();
         });
         show_toast(done, ToastKind::Success);
         pop().await;
      },
      Some(Filled::Dm {
         user,
         name,
         content,
         files,
      }) => {
         let sent = send::send_dm(user, &content, &files).await;
         if sent.is_ok() {
            show_toast(&format!("Message sent to {name}."), ToastKind::Success);
         }
         if still(shown) {
            match sent {
               Ok(()) => close(),
               Err(error) => {
                  with_form(|form| {
                     form.busy = false;
                     form.fail(Some(error))
                  });
               },
            }
         }
      },
   }
}

async fn enter(second: bool) {
   let (form, actions) =
      ask(|palette| (palette.form.is_some(), palette.actions_open())).unwrap_or_default();
   if form && !actions {
      if second || with_form(|form| form.choose(None)) == Some(true) {
         return;
      }
      let (shown, held) = STATE.with_borrow(|state| (state.shown, state.enter.is_some()));
      sleep(TYPED_MS).await;
      if !still(shown) {
         return;
      }
      if !held {
         with_form(|form| {
            form.undo_break();
            Ok(())
         });
      }
      submit().await;
      return;
   }
   if let Some(chosen) = ask(|palette| palette.main_action(second)).flatten() {
      run(chosen).await;
   }
}

/// Enter, or Ctrl+Enter, as [`hold_enter`] took it.
async fn held(keys: &str) {
   if ask(|palette| palette.recording.is_some()) == Some(true) {
      if keys == SECOND {
         recorded(Some(Some(keys.split('+').map(str::to_owned).collect())));
      }
      return;
   }
   enter(keys == SECOND).await;
}

async fn escape() {
   if ask(|palette| palette.recording.is_some()) == Some(true) {
      recorded(None);
      return;
   }
   let done = with_palette(|palette, store| {
      if palette.close_actions() {
         palette.draw()?;
         return Ok(true);
      }
      palette.clear(store)
   });
   if done == Some(false) {
      back_or_close().await;
   }
}

async fn add_file() {
   let shown = STATE.with_borrow(|state| state.shown);
   match files::open("Add file".to_owned(), Vec::new()).await {
      Ok(Some(file)) if still(shown) => {
         with_form(|form| form.add(file));
      },
      Ok(_) => {},
      Err(err) => write(Level::Warn, &format!("the file: {err}")),
   }
}

async fn pressed(tag: u32) {
   let index = tag as usize % RANGE as usize;
   match tag {
      OUTSIDE => close(),
      BACK => pop().await,
      ATTACH => add_file().await,
      KEY_UP | KEY_DOWN => {
         with_palette(|palette, store| palette.step(tag == KEY_DOWN, store));
      },
      KEY_ENTER | KEY_SECOND => enter(tag == KEY_SECOND).await,
      KEY_ESCAPE => escape().await,
      KEY_BACKSPACE => {
         if ask(|palette| palette.recording.is_some()) == Some(true) {
            recorded(Some(None));
         } else if ask(Palette::backs_out) == Some(true) {
            pop().await;
         }
      },
      KEY_ACTIONS => {
         with_palette(|palette, _| palette.toggle_actions());
      },
      _ => {
         match tag / RANGE * RANGE {
            ROW => {
               let action = with_palette(|palette, _| {
                  palette.close_actions();
                  palette.select(index);
                  Ok(palette.main_action(false))
               });
               if let Some(chosen) = action.flatten() {
                  run(chosen).await;
               }
            },
            ACTION => {
               if let Some(chosen) = ask(|palette| palette.action(index)).flatten() {
                  run(chosen).await;
               }
            },
            SUGGESTION => {
               with_form(|form| form.choose(Some(index)));
            },
            REMOVE => {
               with_form(|form| form.remove(index));
            },
            CHOICE => {
               with_form(|form| form.choose_kind(index));
            },
            HOTKEY => {
               let command = STATE.with_borrow(|state| {
                  state
                     .hotkeys
                     .get(index)
                     .filter(|_| state.palette.is_none())
                     .map(|(command, _)| command.clone())
               });
               if let Some(command) = command {
                  run_hotkey(&command).await;
               }
            },
            RECORD => {
               let keys =
                  STATE.with_borrow(|state| state.combos.get(index).map(|(keys, _)| keys.clone()));
               if let Some(keys) = keys {
                  recorded(Some(Some(keys)));
               }
            },
            _ => {},
         }
      },
   }
}

fn follow_place() {
   let place = current_place();
   if let (Some(guild), Some(channel)) = (place.guild, place.channel) {
      STATE.with_borrow_mut(|state| state.places.insert(guild, channel));
   }
}

struct CommandPalette;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, discord_write, files, http, plugins, surfaces],
   description: "Raycast style command palette for running actions anywhere in Discord",
   version: "1.0.1",
   min_sunbird: "2026.12.25.1200",
   author: "justjxke",
   settings: Options,
)]
impl Plugin for CommandPalette {
   async fn init() -> Result<(), String> {
      define_shortcuts(&[settings::Shortcut {
         key:         OPEN.to_owned(),
         title:       "Open palette hotkey".to_owned(),
         description: None,
         default:     Keys {
            key:   "p".to_owned(),
            ctrl:  true,
            shift: true,
            alt:   false,
         },
      }]);
      let moved = listen(
         MOVED,
         Surface::Window.name(),
         WindowKind::ChannelChanged.name(),
         "null",
      )
      .ok();
      STATE.with_borrow_mut(|state| {
         state.store = Store::load();
         state._moved = moved;
      });
      follow_place();
      hold_hotkeys();
      Ok(())
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      if tag != HELD {
         follow_place();
         return;
      }
      if let Some(keys) = Value::parse(&payload).and_then(|key| key.get("id")?.text()) {
         held(&keys).await;
      }
   }

   async fn setting_pressed(key: String) {
      if key != OPEN {
         return;
      }
      match ask(|palette| palette.recording.is_some()) {
         Some(true) => {},
         Some(false) => close(),
         None => open(None).await,
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match event {
         Event::Press => pressed(tag).await,
         Event::Input(text) if tag == SEARCH => {
            with_palette(|palette, store| palette.search(text, store));
         },
         Event::Input(text) | Event::Submit(text) if tag == CSS_TEXT => css::typed(text).await,
         Event::Input(text) => {
            with_form(|form| form.typed(tag, text));
         },
         Event::Dismissed if tag == OVERLAY => close(),
         Event::Dismissed if tag == CSS => css::close(),
         _ => {},
      }
   }
}
