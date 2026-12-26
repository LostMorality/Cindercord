//! Channel tabs, a port of Equicord's: tabs for the channels you visit in a bar
//! above the client, with bookmarks and folders of them below.

mod bookmarks;
mod data;
mod dialogs;
mod page;
mod tabs;

use std::{
   cell::RefCell,
   collections::HashMap,
};

use bookmarks::{
   Bookmark,
   Bookmarks,
   Entry,
   Spot,
   placeholder,
};
use data::{
   Data,
   Waiting,
};
use exports::sunbird::plugin::ui_handler::Event as UiEvent;
use sunbird::plugin::{
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
      now,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Value as Setting,
   },
   storage,
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuSide,
      MenuTarget,
      add_menu_action,
      current_place,
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   MenusKind,
   MenusOp,
   Surface,
   ToJson as _,
};
use tabs::{
   FRIENDS,
   HOME,
   PAGES,
   Tab,
   Tabs,
};

const REFRESH: u32 = 1;
const TYPING: u32 = 2;
const PEOPLE: u32 = 3;
/// Listener tags for the rows in Discord's menus.
const MENU_ROWS: u32 = 1;
const MENU_PRESSED: u32 = 2;
const MENU_THREADS: u32 = 3;
const OPEN_LABEL: &str = "Open in New Tab";
const OPEN_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill-rule="evenodd" d="M10.59 13.41c.41.39.41 1.03 0 1.42-.39.39-1.03.39-1.42 0a5.003 5.003 0 0 1 0-7.07l3.54-3.54a5.003 5.003 0 0 1 7.07 0 5.003 5.003 0 0 1 0 7.07l-1.49 1.49c.01-.82-.12-1.64-.4-2.42l.47-.48a2.982 2.982 0 0 0 0-4.24 2.982 2.982 0 0 0-4.24 0l-3.53 3.53a2.982 2.982 0 0 0 0 4.24zm2.82-4.24c.39-.39 1.03-.39 1.42 0a5.003 5.003 0 0 1 0 7.07l-3.54 3.54a5.003 5.003 0 0 1-7.07 0 5.003 5.003 0 0 1 0-7.07l1.49-1.49c-.01.82.12 1.64.4 2.43l-.47.47a2.982 2.982 0 0 0 0 4.24 2.982 2.982 0 0 0 4.24 0l3.53-3.53a2.982 2.982 0 0 0 0-4.24.973.973 0 0 1 0-1.42z"/></svg>"#;
/// How long a move of ours may take, in milliseconds.
const MOVE_TIME: u64 = 1000;
/// How long someone keeps typing after Discord said so, in milliseconds.
const TYPING_TIME: u64 = 10_000;

const EVENTS: [&str; 6] = [
   "MESSAGE_CREATE",
   "MESSAGE_ACK",
   "TYPING_START",
   "PRESENCE_UPDATE",
   "READY_SUPPLEMENTAL",
   "CHANNEL_CREATE",
];

/// What the menu that is open is about.
#[derive(Clone, Copy)]
enum Menu {
   Tab(u32),
   Mark(Spot),
   Bar,
}

#[derive(Default)]
struct State {
   user:          Option<u64>,
   tabs:          Tabs,
   marks:         Bookmarks,
   /// The channel a bookmark went to without a tab.
   by_mark:       Option<String>,
   here:          Option<Tab>,
   /// Where a move of ours goes, and until when other places are only on its
   /// way.
   going:         Option<(String, u64)>,
   data:          Data,
   /// The names of channels the cache lacks, off the window's title.
   titles:        HashMap<String, String>,
   typing:        HashMap<String, HashMap<u64, u64>>,
   /// None until Discord said who is online.
   online:        Option<HashMap<u64, &'static str>>,
   dms:           HashMap<u64, String>,
   menu:          Option<Menu>,
   refreshing:    bool,
   listener:      Option<Listener>,
   subscriptions: Vec<Subscription>,
   actions:       Vec<Action>,
   menus:         Vec<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

fn with<T>(run: impl FnOnce(&mut State) -> T) -> T {
   STATE.with_borrow_mut(run)
}

#[derive(Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct SavedTabs {
   #[json(default, rename = "openTabs")]
   tabs:  Vec<Tab>,
   #[json(default, rename = "openTabIndex")]
   index: u32,
}

#[derive(Default, sunbird_sdk::ToJson)]
struct BarIcon {
   #[json(skip_if_none)]
   url:     Option<String>,
   #[json(skip_if_none)]
   letters: Option<String>,
   #[json(skip_if_none)]
   svg:     Option<String>,
   #[json(skip_if_none)]
   color:   Option<u32>,
}

#[derive(sunbird_sdk::ToJson)]
struct BarBadge {
   text:    String,
   mention: bool,
}

#[derive(Default, sunbird_sdk::ToJson)]
struct BarTab {
   id:      u32,
   label:   String,
   #[json(skip_if_none)]
   icon:    Option<BarIcon>,
   #[json(skip_if_none)]
   kind:    Option<String>,
   compact: bool,
   #[json(skip_if_none)]
   number:  Option<u32>,
   #[json(skip_if_none)]
   badge:   Option<BarBadge>,
   typing:  bool,
   #[json(skip_if_none)]
   status:  Option<String>,
   quests:  bool,
}

#[derive(sunbird_sdk::ToJson)]
struct BarMark {
   id:     u32,
   label:  String,
   icon:   BarIcon,
   #[json(skip_if_none)]
   folder: Option<bool>,
   inside: bool,
   active: bool,
   #[json(skip_if_none)]
   badge:  Option<BarBadge>,
}

#[derive(sunbird_sdk::ToJson)]
#[expect(clippy::struct_excessive_bools, reason = "each is a switch of the bar")]
struct Bar {
   tabs:            Vec<BarTab>,
   #[json(skip_if_none)]
   selected:        Option<u32>,
   #[json(skip_if_none)]
   marks:           Option<Vec<BarMark>>,
   starred:         bool,
   number_right:    bool,
   wider:           bool,
   width:           u32,
   height:          u32,
   follow:          bool,
   handle:          bool,
   expand_selected: bool,
   expand_hover:    bool,
   bottom:          bool,
   keys:            u32,
   still:           Vec<String>,
}

#[derive(Default, sunbird_sdk::ToJson)]
struct MenuLine {
   id:       String,
   label:    String,
   danger:   bool,
   disabled: bool,
   keep:     bool,
   #[json(skip_if_none)]
   icon:     Option<String>,
   #[json(skip_if_none)]
   checked:  Option<bool>,
   line:     bool,
}

#[derive(sunbird_sdk::ToJson)]
struct MenuArgs {
   id:   String,
   rows: Vec<MenuLine>,
}

fn row(id: &str, label: &str, icon: &str) -> MenuLine {
   MenuLine {
      id: id.to_owned(),
      label: label.to_owned(),
      icon: Some(icon.to_owned()),
      ..MenuLine::default()
   }
}

/// A row without an icon.
fn plain(id: &str, label: &str) -> MenuLine {
   MenuLine {
      icon: None,
      ..row(id, label, "")
   }
}

fn check(id: &str, label: &str, icon: &str, on: bool) -> MenuLine {
   MenuLine {
      checked: Some(on),
      keep: true,
      ..row(id, label, icon)
   }
}

impl MenuLine {
   const fn off_when(mut self, off: bool) -> Self {
      self.disabled = off;
      self
   }

   /// Starts a new group.
   const fn apart(mut self) -> Self {
      self.line = true;
      self
   }
}

fn glyph(name: &str) -> BarIcon {
   BarIcon {
      svg: Some(name.to_owned()),
      ..BarIcon::default()
   }
}

fn badge(waiting: Waiting) -> Option<BarBadge> {
   Some(BarBadge {
      text:    waiting.text()?,
      mention: waiting.mention,
   })
}

impl State {
   /// The picture of a server, or its letters.
   fn server(&self, id: &str) -> BarIcon {
      let guild = self.data.guild(id);
      let url = guild.and_then(|guild| guild.picture.clone());
      BarIcon {
         letters: url
            .is_none()
            .then(|| guild.map_or_else(String::new, |guild| data::acronym(&guild.name))),
         url,
         ..BarIcon::default()
      }
   }

   fn typed(&self, channel: &str) -> bool {
      self
         .typing
         .get(channel)
         .is_some_and(|people| !people.is_empty())
   }

   fn tab(&self, at: usize, tab: &Tab, fallback: bool, status: bool, numbers: u32) -> BarTab {
      let mut shown = BarTab {
         id: tab.id,
         compact: tab.compact,
         number: u32::try_from(at + 1)
            .ok()
            .filter(|number| *number <= numbers),
         ..BarTab::default()
      };
      if let Some((id, name, icon, _)) = tabs::page(&tab.channel) {
         (*name).clone_into(&mut shown.label);
         shown.icon = Some(glyph(icon));
         shown.quests = *id == "__quests__";
         return shown;
      }
      shown.badge = badge(
         self
            .data
            .waiting([tab.channel.as_str()].into_iter(), fallback),
      );
      let channel = self.data.channel(&tab.channel);
      if tab.guild != HOME {
         shown.icon = Some(self.server(&tab.guild));
         let name = channel
            .map(|channel| channel.name.clone())
            .filter(|name| !name.is_empty());
         let name = name.or_else(|| self.titles.get(&tab.channel).cloned());
         if name.is_none() && self.data.guild(&tab.guild).is_none() {
            shown.icon = Some(glyph("CircleX"));
            "Unknown Channel".clone_into(&mut shown.label);
            return shown;
         }
         shown.kind = Some(channel.map_or("Text", |channel| channel.glyph).to_owned());
         shown.typing = self.typed(&tab.channel);
         shown.label = name.unwrap_or_else(|| {
            shown.kind = None;
            server_page(&tab.channel).map_or_else(
               || format!("Unknown Channel ({})", tab.channel),
               str::to_owned,
            )
         });
         return shown;
      }
      let Some(channel) = channel else {
         let (label, icon) = self
            .titles
            .get(&tab.channel)
            .map_or(("Friends", "Friends"), |title| (title.as_str(), "CircleX"));
         label.clone_into(&mut shown.label);
         shown.icon = Some(glyph(icon));
         return shown;
      };
      shown.icon = Some(BarIcon {
         url: channel.picture.clone(),
         ..BarIcon::default()
      });
      shown.typing = self.typed(&tab.channel);
      shown.label.clone_from(&channel.name);
      if channel.is_dm() && status {
         shown.status = channel.person.and_then(|person| {
            let online = self.online.as_ref()?;
            Some(online.get(&person).copied().unwrap_or("offline").to_owned())
         });
      }
      if shown.label.is_empty() {
         let hint = if channel.is_group() {
            "Group DM"
         } else {
            "Unknown User"
         };
         shown.label = self
            .titles
            .get(&tab.channel)
            .cloned()
            .unwrap_or_else(|| hint.to_owned());
      }
      shown
   }

   fn mark_icon(&self, entry: &Entry) -> BarIcon {
      if let Some((_, _, icon, _)) = tabs::page(&entry.channel) {
         return glyph(icon);
      }
      if entry.guild != HOME {
         return self.server(&entry.guild);
      }
      match self
         .data
         .channel(&entry.channel)
         .and_then(|channel| channel.picture.clone())
      {
         Some(url) => {
            BarIcon {
               url: Some(url),
               ..BarIcon::default()
            }
         },
         None => glyph("CircleX"),
      }
   }

   fn bar_marks(&self, dot: bool, fallback: bool) -> Vec<BarMark> {
      let waiting = |channels: &mut dyn Iterator<Item = &str>| {
         dot.then(|| badge(self.data.waiting(channels, fallback)))
            .flatten()
      };
      let lit = page::is(page::INDEPENDENT)
         .then_some(self.here.as_ref())
         .flatten()
         .filter(|here| {
            !self
               .tabs
               .open
               .iter()
               .any(|tab| tab.id == self.tabs.current && tab.shows(here))
         });
      let active = |entry: &Entry| lit.is_some_and(|here| entry.tab().shows(here));
      let mut out = Vec::new();
      for (at, held) in self.marks.list.iter().enumerate() {
         let spot = Spot(at, None);
         if !held.folder {
            let Some(entry) = self.marks.entry(spot) else {
               continue;
            };
            out.push(BarMark {
               id:     spot.id(),
               label:  entry.name.clone(),
               icon:   self.mark_icon(&entry),
               folder: None,
               inside: false,
               active: active(&entry),
               badge:  waiting(&mut [entry.channel.as_str()].into_iter()),
            });
            continue;
         }
         out.push(BarMark {
            id:     spot.id(),
            label:  held.name.clone(),
            icon:   BarIcon {
               color: Some(dialogs::color(&held.color)),
               ..glyph(dialogs::icon_name(held.icon.as_deref()))
            },
            folder: Some(held.open),
            inside: false,
            active: false,
            badge:  waiting(&mut held.inside.iter().map(|entry| entry.channel.as_str())),
         });
         if held.open {
            out.extend(held.inside.iter().enumerate().map(|(inside, entry)| {
               BarMark {
                  id:     Spot(at, Some(inside)).id(),
                  label:  entry.name.clone(),
                  icon:   self.mark_icon(entry),
                  folder: None,
                  inside: true,
                  active: active(entry),
                  badge:  waiting(&mut [entry.channel.as_str()].into_iter()),
               }
            }));
         }
      }
      out
   }

   fn bar(&self) -> Bar {
      let fallback = page::is(page::FALLBACK);
      let status = page::is(page::STATUS);
      let keys = page::number_keys();
      let numbers = if page::is(page::NUMBERS) { keys } else { 0 };
      let (width, height) = page::size();
      let tabs = self.tabs.open.iter().enumerate();
      Bar {
         tabs: tabs
            .map(|(at, tab)| self.tab(at, tab, fallback, status, numbers))
            .collect(),
         selected: self.by_mark.is_none().then_some(self.tabs.current),
         marks: page::is(page::BOOKMARK_BAR)
            .then(|| self.bar_marks(page::is(page::BOOKMARK_DOT), fallback)),
         starred: self
            .here
            .as_ref()
            .is_some_and(|here| self.marks.find(&here.channel).is_some()),
         number_right: page::number_right(),
         wider: page::is(page::WIDER),
         width,
         height,
         follow: page::is(page::FOLLOW),
         handle: page::is(page::HANDLE),
         expand_selected: page::is(page::EXPAND_SELECTED),
         expand_hover: page::is(page::EXPAND_HOVER),
         bottom: page::at_bottom(),
         keys,
         still: page::still(),
      }
   }

   /// Every channel the bar shows, and the open one.
   fn places(&self) -> Vec<Tab> {
      let marks = self.marks.list.iter().flat_map(|held| {
         let own = (!held.folder).then(|| Tab::at(&held.guild, &held.channel));
         own.into_iter().chain(held.inside.iter().map(Entry::tab))
      });
      self
         .tabs
         .open
         .iter()
         .chain(&self.here)
         .cloned()
         .chain(marks)
         .collect()
   }

   fn shows(&self, channel: &str) -> bool {
      self.places().iter().any(|place| place.channel == channel)
   }

   /// The name a bookmark of `channel` starts with.
   fn usual_name(&self, channel: &str) -> String {
      let named = self.data.channel(channel).map(|held| {
         if held.is_dm() || held.name.is_empty() {
            held
               .account
               .clone()
               .unwrap_or_else(|| "Unknown User".to_owned())
         } else {
            format!("#{}", held.name)
         }
      });
      placeholder(channel, named)
   }

   fn save_tabs(&self) {
      let index = self
         .tabs
         .index(self.tabs.current)
         .and_then(|at| u32::try_from(at).ok());
      let saved = SavedTabs {
         tabs:  self.tabs.open.clone(),
         index: index.unwrap_or(0),
      };
      self.store("tabs", &saved.to_json());
   }

   fn save_marks(&self) {
      self.store("bookmarks", &self.marks.to_json());
   }

   /// Remembers how much is unread in the bar for after a restart.
   fn keep_counts(&mut self) {
      if !page::is(page::FALLBACK) {
         return;
      }
      let places = self.places();
      if self
         .data
         .keep(places.iter().map(|place| place.channel.as_str()))
      {
         self.store("unread", &self.data.known.to_json());
      }
   }

   fn store(&self, what: &str, json: &str) {
      if let Some(user) = self.user
         && let Err(err) = storage::set(&format!("{what}:{user}"), json)
      {
         write(Level::Warn, &format!("{what} not saved: {err:?}"));
      }
   }
}

fn server_page(channel: &str) -> Option<&'static str> {
   Some(match channel {
      "customize-community" => "Channels & Roles",
      "channel-browser" => "Browse Channels",
      "shop" => "Server Shop",
      "member-safety" => "Members",
      "@home" => "Server Guide",
      _ => return None,
   })
}

fn bar_call(args: &str) -> Option<String> {
   match call(Surface::Menus.name(), MenusOp::TabBar.name(), args) {
      Ok(reply) => Some(reply),
      Err(err) => {
         write(
            Level::Warn,
            &format!("the tab bar was refused: {}", err.name()),
         );
         None
      },
   }
}

fn draw() {
   let bar = with(|state| {
      state.user?;
      state.keep_counts();
      Some(state.bar().to_json())
   });
   bar_call(&bar.unwrap_or_else(|| r#"{"remove":true}"#.to_owned()));
}

/// The names of Discord's icons, for the folders.
fn icon_names() -> Vec<String> {
   bar_call(r#"{"icons":true}"#)
      .and_then(|reply| <Vec<String> as FromJson>::parse(&reply))
      .unwrap_or_default()
}

/// Reads the cache again soon, however often this is asked.
fn refresh() {
   if !with(|state| std::mem::replace(&mut state.refreshing, true)) {
      defer(REFRESH, 0);
   }
}

/// Shows the tabs as they are now, and saves them.
fn update_tabs() {
   with(|state| state.save_tabs());
   draw();
   refresh();
}

fn update_marks() {
   with(|state| state.save_marks());
   draw();
   refresh();
}

/// Goes to the place of a tab that was just picked, if one was, then shows the
/// tabs.
fn go(to: Option<Tab>) {
   if let Some(to) = to {
      let there = with(|state| {
         state.by_mark = None;
         let there = to.message.is_none()
            && state
               .here
               .as_ref()
               .is_some_and(|here| here.channel == to.channel);
         if !there {
            state.going = Some((to.channel.clone(), now() + MOVE_TIME));
         }
         there
      });
      if !there {
         visit(&to);
      }
   }
   update_tabs();
}

fn visit(to: &Tab) {
   if let Err(err) = open_url(&to.address()) {
      write(
         Level::Warn,
         &format!("couldn't go to a tab: {}", err.name()),
      );
   }
}

fn load<T: FromJson + Default>(what: &str, user: u64) -> T {
   storage::get(&format!("{what}:{user}"))
      .and_then(|raw| T::parse(&raw))
      .unwrap_or_default()
}

/// The tabs of the last session. Says so when there are none to go back to.
fn last_session(user: u64) -> SavedTabs {
   let saved = storage::get(&format!("tabs:{user}")).map(|raw| SavedTabs::parse(&raw));
   if matches!(saved, Some(None)) {
      toast("Failed to load saved tabs");
   }
   let saved = saved.flatten().unwrap_or_default();
   if saved.tabs.is_empty() {
      toast("Failed to restore tabs");
   }
   saved
}

/// The names of the tabs in the startup set of `user`.
fn preset_names(user: Option<u64>) -> String {
   let Some(user) = user else {
      return String::new();
   };
   if storage::get(&format!("preset:{user}")).is_none() {
      return "Friends".to_owned();
   }
   load::<Vec<String>>("presetNames", user).join(", ")
}

/// Sets the bar up for who is signed in.
fn start(user: Option<u64>) {
   page::define(&preset_names(user));
   let to = with(|state| {
      state.user = user;
      state.tabs = Tabs::default();
      state.marks = Bookmarks::default();
      state.data = Data::default();
      state.by_mark = None;
      state.going = None;
      state.here = None;
      state.titles.clear();
      state.typing.clear();
      state.dms.clear();
      let user = user?;
      state.data.known = load("unread", user);
      state.marks = load("bookmarks", user);
      for held in &mut state.marks.list {
         held.open = false;
      }
      let saved: SavedTabs = match page::choice(page::STARTUP).as_deref() {
         Some("remember") => last_session(user),
         Some("preset") => {
            SavedTabs {
               index: 0,
               ..load("preset", user)
            }
         },
         _ => SavedTabs::default(),
      };
      if saved.tabs.is_empty() {
         return None;
      }
      state
         .tabs
         .restore(saved.tabs, usize::try_from(saved.index).unwrap_or(0));
      state.tabs.picked().map(|tab| tab.clone())
   });
   draw();
   if let Some(to) = to {
      with(|state| state.going = Some((to.channel.clone(), now() + MOVE_TIME)));
      visit(&to);
   }
   defer(PEOPLE, 0);
   refresh();
}

/// The page or channel Discord shows.
fn place(channel: Option<&str>, guild: Option<&str>, title: &str) -> Option<Tab> {
   let name = title.strip_suffix(" - Discord").unwrap_or(title);
   let name = if name == "Discover" {
      "Discovery"
   } else {
      name
   };
   if let Some((id, ..)) = PAGES.iter().find(|(_, page, ..)| *page == name) {
      return Some(Tab::at(HOME, id));
   }
   match (channel, guild) {
      (Some(channel), guild) => Some(Tab::at(guild.unwrap_or(HOME), channel)),
      (None, None) => Some(Tab::at(HOME, FRIENDS)),
      (None, Some(_)) => None,
   }
}

/// The channel's name out of the window's title.
fn titled(title: &str) -> Option<String> {
   let name = title.strip_suffix(" - Discord")?;
   let name = name
      .split(" | ")
      .next()?
      .trim_start_matches(['#', '@'])
      .trim();
   (!name.is_empty()).then(|| name.to_owned())
}

/// Discord shows another page.
fn opened(json: &Value) {
   let text = |key: &str| json.get(key).and_then(|value| value.text());
   let title = text("title").unwrap_or_default();
   let Some(to) = place(text("channel").as_deref(), text("guild").as_deref(), &title) else {
      return;
   };
   if with(|state| state.user.is_none()) {
      let Some(user) = current_user() else {
         return;
      };
      start(Some(user));
   }
   let rules = page::rules();
   let shown = with(|state| {
      if let Some((target, until)) = state.going.take() {
         if target != to.channel && now() < until {
            state.going = Some((target, until));
            return false;
         }
      }
      if tabs::page(&to.channel).is_none()
         && let Some(name) = titled(&title)
      {
         state.titles.insert(to.channel.clone(), name);
      }
      state.here = Some(to.clone());
      if state.by_mark.as_ref() != Some(&to.channel) {
         let was = state.by_mark.take();
         if was.is_none()
            || state
               .tabs
               .picked()
               .is_none_or(|tab| tab.channel != to.channel)
         {
            state.tabs.moved(&to, now(), &rules);
         }
      }
      true
   });
   if shown {
      update_tabs();
   }
}

fn pick(id: u32) {
   go(with(|state| state.tabs.pick(id)));
}

fn close(id: u32) {
   go(with(|state| state.tabs.close(id)));
}

/// Another tab at the page that is open.
fn another() {
   let rules = page::rules();
   go(with(|state| {
      let here = state
         .here
         .clone()
         .or_else(|| state.tabs.picked().map(|tab| tab.clone()))?;
      state.tabs.create(
         Tab::at(&here.guild, &here.channel),
         true,
         None,
         false,
         &rules,
      )
   }));
}

fn create(tab: Tab, switch: bool) {
   let rules = page::rules();
   go(with(|state| {
      state.tabs.create(tab, switch, None, true, &rules)
   }));
}

/// Opens a bookmark in a tab behind the one that is picked.
fn create_behind(entry: &Entry) {
   let rules = page::rules();
   go(with(|state| {
      state.tabs.create(entry.tab(), false, None, false, &rules)
   }));
}

fn beside(forward: bool) {
   if let Some(id) = with(|state| state.tabs.beside(forward)) {
      pick(id);
   }
}

/// A bookmark or folder was clicked.
fn mark_pressed(spot: Spot) {
   let entry = with(|state| {
      if spot.1.is_none()
         && let Some(folder) = state.marks.folder_mut(spot.0)
      {
         folder.open = !folder.open;
         return None;
      }
      let entry = state.marks.entry(spot)?;
      if page::is(page::INDEPENDENT) {
         state.by_mark = Some(entry.channel.clone());
         state.going = Some((entry.channel.clone(), now() + MOVE_TIME));
      }
      Some(entry)
   });
   if let Some(entry) = entry {
      visit(&entry.tab());
   }
   draw();
}

fn star() {
   with(|state| {
      let Some(here) = state.here.clone() else {
         return;
      };
      if let Some(spot) = state.marks.find(&here.channel) {
         state.marks.remove(spot);
      } else {
         let entry = state.new_mark(&here);
         state.marks.add(entry, None);
      }
   });
   update_marks();
}

impl State {
   fn new_mark(&self, tab: &Tab) -> Entry {
      Entry {
         channel: tab.channel.clone(),
         guild:   tab.guild.clone(),
         name:    self.usual_name(&tab.channel),
      }
   }

   fn bookmark_bar(&self) -> MenuLine {
      check(
         "bar",
         "Bookmark Bar",
         "StarOutline",
         page::is(page::BOOKMARK_BAR),
      )
      .apart()
   }

   fn tab_menu(&self, id: u32) -> Option<Vec<MenuLine>> {
      let at = self.tabs.index(id)?;
      let tab = self.tabs.get(id)?;
      let count = self.tabs.open.len();
      let mut rows = Vec::new();
      if self.data.channel(&tab.channel).is_some() {
         rows.push(
            row("read", "Mark As Read", "BookCheck").off_when(!self.data.unread(&tab.channel)),
         );
      }
      rows.push(check("compact", "Compact", "WindowTopOutline", tab.compact));
      if count > 1 {
         rows.push(row("close", "Close Tab", "XLargeBold").apart());
         rows.push(row("others", "Close Other Tabs", "XLargeBold"));
         rows.push(row("right", "Close Tabs to the Right", "XLargeBold").off_when(at + 1 == count));
         rows.push(row("left", "Close Tabs to the Left", "XLargeBold").off_when(at == 0));
         rows.push(
            row("reopen", "Reopen Closed Tab", "Unsend").off_when(self.tabs.closed.is_empty()),
         );
      }
      rows.push(self.bookmark_bar());
      Some(rows)
   }

   fn mark_menu(&self, spot: Spot) -> Option<Vec<MenuLine>> {
      let mut rows = Vec::new();
      let dot = page::is(page::BOOKMARK_DOT);
      if let Some(inside) = spot.1 {
         let entry = self.marks.list.get(spot.0)?.inside.get(inside)?;
         rows.push(plain("edit", "Edit Bookmark"));
         rows.push(plain("delete", "Delete Bookmark"));
         rows.push(plain("out", "Remove from Folder"));
         if dot && self.data.unread(&entry.channel) {
            rows.push(plain("read", "Mark As Read"));
         }
         return Some(rows);
      }
      let held: &Bookmark = self.marks.list.get(spot.0)?;
      if held.folder {
         rows.push(row("all", "Open All Bookmarks", "Star"));
      } else {
         if dot {
            rows.push(
               row("read", "Mark As Read", "BookCheck").off_when(!self.data.unread(&held.channel)),
            );
         }
         rows.push(row("open", "Open in New Tab", "LinkExternalSmall"));
      }
      rows.push(row("edit", "Edit Bookmark", "Pencil").apart());
      rows.push(row("delete", "Delete Bookmark", "Trash"));
      rows.push(row("file", "Add Bookmark to Folder", "Pencil").off_when(held.folder));
      rows.push(self.bookmark_bar());
      Some(rows)
   }
}

fn show_menu(menu: Menu) {
   let rows = with(|state| {
      let rows = match menu {
         Menu::Tab(id) => state.tab_menu(id)?,
         Menu::Mark(spot) => state.mark_menu(spot)?,
         Menu::Bar => {
            vec![MenuLine {
               icon: None,
               line: false,
               ..state.bookmark_bar()
            }]
         },
      };
      state.menu = Some(menu);
      Some(rows)
   });
   let Some(rows) = rows else {
      return;
   };
   let args = MenuArgs {
      id: "channel-tabs".to_owned(),
      rows,
   };
   if let Err(err) = call(
      Surface::Menus.name(),
      MenusOp::TabMenu.name(),
      &args.to_json(),
   ) {
      write(Level::Warn, &format!("no menu: {}", err.name()));
   }
}

async fn row_pressed(row: &str) {
   if row == "bar" {
      settings::set(
         page::BOOKMARK_BAR,
         &Setting::Switch(!page::is(page::BOOKMARK_BAR)),
      );
      draw();
      return;
   }
   match with(|state| state.menu) {
      Some(Menu::Tab(id)) => tab_row(id, row).await,
      Some(Menu::Mark(spot)) => mark_row(spot, row).await,
      Some(Menu::Bar) | None => {},
   }
}

async fn tab_row(id: u32, row: &str) {
   let rules = page::rules();
   let to = match row {
      "read" => {
         if let Some(tab) = with(|state| state.tabs.get(id).cloned()) {
            mark_read(&tab.channel).await;
         }
         return;
      },
      "compact" => {
         with(|state| {
            if let Some(at) = state.tabs.index(id) {
               let tab = &mut state.tabs.open[at];
               tab.compact = !tab.compact;
            }
         });
         None
      },
      "close" => with(|state| state.tabs.close(id)),
      "others" => with(|state| state.tabs.close_others(id)),
      "right" => with(|state| state.tabs.close_right(id)),
      "left" => with(|state| state.tabs.close_left(id)),
      "reopen" => with(|state| state.tabs.reopen(&rules)),
      _ => return,
   };
   go(to);
}

async fn mark_row(spot: Spot, row: &str) {
   let entry = with(|state| state.marks.entry(spot));
   match (row, entry) {
      ("read", Some(entry)) => mark_read(&entry.channel).await,
      ("open", Some(entry)) => create_behind(&entry),
      ("all", _) => {
         let inside = with(|state| {
            state
               .marks
               .folder(spot.0)
               .map(|folder| folder.inside.clone())
         });
         for entry in inside.unwrap_or_default() {
            create_behind(&entry);
         }
      },
      ("edit", entry) => {
         with(|state| {
            let usual = entry.map_or_else(String::new, |entry| state.usual_name(&entry.channel));
            dialogs::edit(&state.marks, spot, usual);
         });
      },
      ("delete", None) => dialogs::delete(spot.0),
      ("delete", Some(_)) => {
         with(|state| state.marks.remove(spot));
         update_marks();
      },
      ("file", Some(_)) => with(|state| dialogs::file(&state.marks, spot)),
      ("out", Some(_)) => {
         with(|state| state.marks.file(spot, None));
         update_marks();
      },
      _ => {},
   }
}

/// Marks a channel read, as Discord does when you ask it to.
async fn mark_read(channel: &str) {
   let Some(last) = with(|state| state.data.last(channel)) else {
      return;
   };
   let sent = send(Write {
      method: WriteMethod::Post,
      path:   format!("/channels/{channel}/messages/{last}/ack"),
      body:   Some(r#"{"token":null}"#.to_owned()),
   })
   .await;
   match sent {
      Ok(_) => {
         with(|state| state.data.read(channel, last));
         draw();
      },
      Err(err) => write(Level::Warn, &format!("not marked as read: {err:?}")),
   }
}

/// Something in the bar was used.
async fn used(json: &Value) {
   let text = |key: &str| json.get(key).and_then(|value| value.text());
   let number = |key: &str| {
      json
         .get(key)
         .and_then(|value| value.unsigned())
         .and_then(|value| u32::try_from(value).ok())
   };
   let id = number("id");
   let button = text("button").unwrap_or_default();
   match (text("what").unwrap_or_default().as_str(), id) {
      ("open", _) => opened(json),
      ("tab", Some(id)) => {
         match button.as_str() {
            "middle" => close(id),
            "right" => show_menu(Menu::Tab(id)),
            _ => pick(id),
         }
      },
      ("close", Some(id)) => close(id),
      ("new", _) => another(),
      ("star", _) => star(),
      ("bar", _) => show_menu(Menu::Bar),
      ("mark", Some(id)) => {
         if let Some(spot) = Spot::of(id) {
            match button.as_str() {
               "right" => show_menu(Menu::Mark(spot)),
               "left" => mark_pressed(spot),
               _ => {},
            }
         }
      },
      ("move-tab", Some(id)) => {
         if let Some(to) = number("to") {
            with(|state| state.tabs.shift(id, to));
            update_tabs();
         }
      },
      ("move-mark", Some(id)) => {
         if let (Some(from), Some(to)) = (Spot::of(id), number("to").and_then(Spot::of)) {
            with(|state| state.marks.shift(from, to));
            update_marks();
         }
      },
      ("tab-to-mark", Some(id)) => {
         let folder = number("folder").and_then(Spot::of).map(|spot| spot.0);
         with(|state| {
            if let Some(tab) = state.tabs.get(id).cloned() {
               let entry = state.new_mark(&tab);
               state.marks.add(entry, folder);
            }
         });
         update_marks();
      },
      ("mark-to-folder", Some(id)) => {
         let folder = number("folder").and_then(Spot::of).map(|spot| spot.0);
         if let Some(from) = Spot::of(id) {
            with(|state| state.marks.file(from, folder));
            update_marks();
         }
      },
      ("width", _) => {
         if let Some(width) = number("width") {
            page::set_width(width);
            draw();
         }
      },
      ("row", _) => {
         if let Some(row) = text("row") {
            row_pressed(&row).await;
         }
      },
      _ => {},
   }
}

fn status_name(presence: &Value) -> Option<(u64, &'static str)> {
   let user = presence
      .get("user")
      .and_then(|user| user.get("id"))
      .or_else(|| presence.get("user_id"))?
      .unsigned()?;
   let status = match presence.get("status")?.text()?.as_str() {
      "online" => "online",
      "idle" => "idle",
      "dnd" => "dnd",
      _ => "offline",
   };
   Some((user, status))
}

/// Takes in who is online when Discord starts.
fn all_online(json: &Value) {
   let mut online = HashMap::new();
   if let Some(merged) = json.get("merged_presences") {
      let friends = merged
         .get("friends")
         .map(|list| list.items())
         .unwrap_or_default();
      let guilds = merged
         .get("guilds")
         .map(|list| list.items())
         .unwrap_or_default();
      online.extend(
         guilds
            .iter()
            .flat_map(Value::items)
            .filter_map(|one| status_name(&one)),
      );
      online.extend(friends.iter().filter_map(status_name));
   }
   with(|state| state.online = Some(online));
   draw();
}

fn message(payload: &Payload, channel: u64) {
   let id = channel.to_string();
   let redraw = with(|state| {
      if !state.shows(&id) {
         return false;
      }
      if let Some(author) = payload.author() {
         if let Some(people) = state.typing.get_mut(&id) {
            people.remove(&author);
         }
         if Some(author) != state.user {
            state.data.arrived(&id, payload.id().unwrap_or(0));
         }
      }
      true
   });
   if redraw {
      refresh();
   }
}

fn gateway(payload: &Payload) {
   let channel = payload.channel();
   match (payload.event().as_str(), channel) {
      ("MESSAGE_CREATE", Some(channel)) => message(payload, channel),
      ("MESSAGE_ACK", Some(channel)) => {
         let id = channel.to_string();
         let json = payload.json();
         let last = json
            .get("message_id")
            .and_then(|value| value.unsigned())
            .unwrap_or(0);
         let by_hand = json.get("manual").and_then(|value| value.boolean()) == Some(true);
         let mentions = json
            .get("mention_count")
            .and_then(|value| value.unsigned())
            .unwrap_or(0);
         let shown = with(|state| {
            if by_hand {
               state.data.unread_from(&id, last, mentions);
            } else {
               state.data.read(&id, last);
            }
            state.shows(&id)
         });
         if shown {
            draw();
            refresh();
         }
      },
      ("TYPING_START", Some(channel)) => {
         let id = channel.to_string();
         let person = payload
            .json()
            .get("user_id")
            .and_then(|value| value.unsigned());
         let person = payload.author().or(person);
         let shown = with(|state| {
            let Some(person) =
               person.filter(|person| Some(*person) != state.user && state.shows(&id))
            else {
               return false;
            };
            let until = now() + TYPING_TIME;
            state
               .typing
               .entry(id)
               .or_default()
               .insert(person, until)
               .is_none()
         });
         if shown {
            draw();
            defer(TYPING, 0);
         }
      },
      ("PRESENCE_UPDATE", _) => {
         let wanted = with(|state| {
            payload.guild().is_none()
               || state.tabs.open.iter().any(|tab| {
                  state
                     .data
                     .channel(&tab.channel)
                     .is_some_and(data::Channel::is_dm)
               })
         });
         if !wanted {
            return;
         }
         let Some((person, status)) = status_name(&payload.json()) else {
            return;
         };
         let shown = with(|state| {
            if let Some(online) = &mut state.online {
               online.insert(person, status);
            }
            state.tabs.open.iter().any(|tab| {
               state
                  .data
                  .channel(&tab.channel)
                  .is_some_and(|channel| channel.person == Some(person))
            })
         });
         if shown {
            draw();
         }
      },
      ("READY_SUPPLEMENTAL", _) => {
         all_online(&payload.json());
         refresh();
      },
      ("CHANNEL_CREATE", _) => defer(PEOPLE, 300),
      _ => {},
   }
}

/// Listens for the rows and presses of the menu on `target`. `None` where the
/// host can't place rows there.
fn listen_menu(target: MenuTarget) -> Option<Vec<Listener>> {
   let on = |tag: u32, kind: MenusKind, name: &str| {
      let only = format!(r#"{{"target":"{name}"}}"#);
      listen(tag, Surface::Menus.name(), kind.name(), &only).ok()
   };
   let name = if target == MenuTarget::User {
      "user"
   } else {
      "channel"
   };
   let mut held = vec![
      on(MENU_ROWS, MenusKind::Rows, name)?,
      on(MENU_PRESSED, MenusKind::Pressed, name)?,
   ];
   if target != MenuTarget::User {
      // The host tells a channel's type only while something listens on one.
      held.extend(on(MENU_THREADS, MenusKind::Rows, "thread"));
      held.extend(on(MENU_ROWS, MenusKind::Rows, "channel-mention"));
      held.extend(on(MENU_PRESSED, MenusKind::Pressed, "channel-mention"));
   }
   Some(held)
}

/// The places of a person's menu that is about the channel it is opened in.
const IN_CHANNEL: [&str; 3] = [
   "GuildChannelUserContextMenu",
   "GroupDMUserContextMenu",
   "ThreadUserContextMenu",
];

/// What a `menus` payload's menu is on: the open channel for a person in it.
fn menu_subject(payload: &Value) -> Option<(MenuTarget, u64)> {
   let context = payload.get("context")?;
   let id = |key: &str| context.get(key).and_then(|id| id.unsigned());
   match payload.get("target")?.text()?.as_str() {
      "user" => {
         let here = context
            .get("location")
            .and_then(|location| location.text())
            .filter(|location| IN_CHANNEL.contains(&location.as_str()))
            .and_then(|_| current_place().channel);
         match here {
            Some(channel) => Some((MenuTarget::Channel, channel)),
            None => Some((MenuTarget::User, id("user_id")?)),
         }
      },
      "channel" | "channel-mention" => Some((MenuTarget::Channel, id("channel_id")?)),
      _ => None,
   }
}

/// Whether the menu on `id` gets the row: for people, where there is a DM to
/// open.
fn opens(target: MenuTarget, id: u64) -> bool {
   target != MenuTarget::User || with(|state| state.dms.contains_key(&id))
}

async fn open_in_tab(target: MenuTarget, id: u64) {
   let tab = if target == MenuTarget::User {
      with(|state| state.dms.get(&id).map(|channel| Tab::at(HOME, channel)))
   } else {
      let place = current_place();
      let here = place
         .guild
         .filter(|_| place.channel == Some(id))
         .map(|guild| guild.to_string());
      let guild = match here {
         Some(guild) => Some(guild),
         None => data::guild_of(id).await,
      };
      Some(Tab::at(guild.as_deref().unwrap_or(HOME), &id.to_string()))
   };
   if let Some(tab) = tab {
      create(tab, page::is(page::SWITCH));
   }
}

struct ChannelTabs;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_write, gateway, surfaces],
   description: "Group your commonly visited channels in tabs, like a browser",
   version: "1.0.6",
   min_sunbird: "2026.12.25.1200",
   author: "Glitxh, based on Equicord's ChannelTabs by TheSun, TheKodeToad, keifufu, Nickyux, DiabeloDEV, justjxke and keircn",
)]
impl Plugin for ChannelTabs {
   async fn init() -> Result<(), String> {
      page::define(&preset_names(current_user()));
      page::shortcuts();
      let listener = listen(0, Surface::Menus.name(), MenusKind::TabBar.name(), "null")
         .map_err(|err| format!("no tab bar here: {}", err.name()))?;
      let everything = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut subscriptions = Vec::new();
      for event in EVENTS {
         match subscribe(0, event, everything) {
            Ok(subscription) => subscriptions.push(subscription),
            Err(err) => write(Level::Info, &format!("{event} unavailable: {}", err.name())),
         }
      }
      let action = MenuAction {
         row:         Choice {
            label:  OPEN_LABEL.to_owned(),
            icon:   Some(Icon::Svg(OPEN_ICON.to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      };
      let mut actions = Vec::new();
      let mut menus = Vec::new();
      for target in page::MENUS {
         if let Some(held) = listen_menu(target) {
            menus.extend(held);
            continue;
         }
         match add_menu_action(0, target, &action) {
            Ok(held) => {
               _ = held.place(MenuSide::With, "channel-copy-link");
               actions.push(held);
            },
            Err(err) => write(Level::Info, &format!("no row in a menu: {}", err.name())),
         }
      }
      with(|state| {
         state.listener = Some(listener);
         state.subscriptions = subscriptions;
         state.actions = actions;
         state.menus = menus;
      });
      start(current_user());
      Ok(())
   }

   async fn deferred(tag: u32, id: u64) {
      match tag {
         REFRESH => {
            sleep(300).await;
            let (user, places) = with(|state| {
               state.refreshing = false;
               (state.user, state.places())
            });
            let fresh = data::load(places).await;
            let same = with(|state| {
               let same = state.user == user;
               if same {
                  state.data.update(fresh);
               }
               same
            });
            if same {
               draw();
            }
         },
         TYPING => {
            sleep(10_100).await;
            let time = now();
            with(|state| {
               for people in state.typing.values_mut() {
                  people.retain(|_, until| *until > time);
               }
               state.typing.retain(|_, people| !people.is_empty());
            });
            draw();
         },
         PEOPLE => {
            // The cache is written a little late.
            sleep(u32::try_from(id).unwrap_or(300)).await;
            let dms = data::dms().await;
            with(|state| state.dms = dms);
         },
         _ => {},
      }
   }

   async fn account_switched(user: u64) {
      dialogs::close();
      start(Some(user));
   }

   fn surface_filter(tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag != MENU_ROWS {
         return None;
      }
      let payload = Value::parse(&payload)?;
      let (target, id) = menu_subject(&payload)?;
      let kind = payload
         .get("context")?
         .get("type")
         .and_then(|kind| kind.unsigned());
      let thread = matches!(kind, Some(10..=12));
      (!thread && opens(target, id)).then(|| {
         format!(
            r#"[{{"id":"open","label":"{OPEN_LABEL}","icon":{},"group":["channel-copy-link"],"alone":true}}]"#,
            OPEN_ICON.to_json()
         )
      })
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      let Some(json) = Value::parse(&payload) else {
         return;
      };
      if tag != MENU_PRESSED {
         used(&json).await;
      } else if let Some((target, id)) = menu_subject(&json) {
         open_in_tab(target, id).await;
      }
   }

   async fn setting_pressed(key: String) {
      match key.as_str() {
         page::SET_PRESET => {
            let user = with(|state| {
               let names = state
                  .tabs
                  .open
                  .iter()
                  .map(|tab| state.tab(0, tab, false, false, 0).label)
                  .collect::<Vec<_>>();
               let saved = SavedTabs {
                  tabs:  state.tabs.open.clone(),
                  index: 0,
               };
               state.store("preset", &saved.to_json());
               state.store("presetNames", &names.to_json());
               state.user
            });
            page::define(&preset_names(user));
         },
         page::KEY_CLOSE => {
            if let Some(id) = with(|state| state.by_mark.is_none().then_some(state.tabs.current)) {
               close(id);
            }
         },
         page::KEY_NEW => another(),
         page::KEY_NEXT => beside(true),
         page::KEY_BACK => beside(false),
         _ => {},
      }
   }

   async fn setting_changed(_key: String, _value: Setting) {
      page::shortcuts();
      draw();
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      gateway(payload);
   }

   fn menu_action_visible(_tag: u32, target: MenuTarget, id: u64) -> bool {
      opens(target, id)
   }

   async fn menu_action(_tag: u32, _child: Option<u32>, target: MenuTarget, id: u64) {
      open_in_tab(target, id).await;
   }

   async fn ui_event(tag: u32, event: UiEvent, _place: Place) {
      if with(|state| dialogs::event(tag, event, &mut state.marks)) {
         update_marks();
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_page_is_known_by_the_title_when_there_is_no_channel() {
      let at = |channel, guild, title: &str| {
         place(channel, guild, title).map(|tab| (tab.guild, tab.channel))
      };
      let tab = |guild: &str, channel: &str| Some((guild.to_owned(), channel.to_owned()));
      assert_eq!(
         at(Some("5"), Some("1"), "Quests - Discord"),
         tab(HOME, "__quests__")
      );
      assert_eq!(
         at(Some("5"), Some("1"), "#general | A - Discord"),
         tab("1", "5")
      );
      assert_eq!(at(Some("5"), None, "@someone - Discord"), tab(HOME, "5"));
      assert_eq!(at(None, None, "Discord"), tab(HOME, FRIENDS));
      assert_eq!(at(None, Some("1"), "A - Discord"), None);
      assert_eq!(titled("#general | A - Discord").as_deref(), Some("general"));
   }
}
