//! Port of Equicord's DraftNavigator by rot.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/draftNavigator
//!
//! The drafts are those Discord keeps in its cache. It writes them there a
//! while after they are typed, so the plugin also remembers what each message
//! box it has seen still holds.

mod panel;
mod places;

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::{
      BTreeMap,
      BTreeSet,
   },
};

use exports::sunbird::plugin::ui_handler::Event;
use panel::Panel;
use sunbird::plugin::{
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
      Field,
      FieldKind,
      Kind,
      define_page,
   },
   storage,
   stores::{
      Cell as Stored,
      sql,
   },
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
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      UiError,
      mount,
      open_url,
   },
};
use sunbird_sdk::{
   ComposerKind,
   ComposerOp,
   PluginStoreKind,
   PluginStoreOp,
   Slot,
   Surface,
};

const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#000" d="M8 3C7.44771 3 7 3.44772 7 4V5C7 5.55228 7.44772 6 8 6H16C16.5523 6 17 5.55228 17 5V4C17 3.44772 16.5523 3 16 3H15.1245C14.7288 3 14.3535 2.82424 14.1002 2.52025L13.3668 1.64018C13.0288 1.23454 12.528 1 12 1C11.472 1 10.9712 1.23454 10.6332 1.64018L9.8998 2.52025C9.64647 2.82424 9.27121 3 8.8755 3H8Z"/><path fill="#000" fill-rule="evenodd" clip-rule="evenodd" d="M19 4.49996V4.99996C19 6.65681 17.6569 7.99996 16 7.99996H8C6.34315 7.99996 5 6.65681 5 4.99996V4.49996C5 4.22382 4.77446 3.99559 4.50209 4.04109C3.08221 4.27826 2 5.51273 2 6.99996V19C2 20.6568 3.34315 22 5 22H19C20.6569 22 22 20.6568 22 19V6.99996C22 5.51273 20.9178 4.27826 19.4979 4.04109C19.2255 3.99559 19 4.22382 19 4.49996ZM8 12C7.44772 12 7 12.4477 7 13C7 13.5522 7.44772 14 8 14H16C16.5523 14 17 13.5522 17 13C17 12.4477 16.5523 12 16 12H8ZM7 17C7 16.4477 7.44772 16 8 16H13C13.5523 16 14 16.4477 14 17C14 17.5522 13.5523 18 13 18H8C7.44772 18 7 17.5522 7 17Z"/></svg>"##;

const OPEN: &str = "open";
/// How long typing goes on before the drafts are written down.
const SAVE_MS: u32 = 2_000;
/// How long after a message box took another text it is drawn in its channel.
const DRAWN_MS: u32 = 100;
/// The first draft's Jump button, the others after it.
const JUMP: u32 = 1_000;

const BUTTON: u32 = 1;
const PANEL: u32 = 2;
const SEARCH: u32 = 3;
const CLOSE: u32 = 4;
const DRAFT: u32 = 5;
const SAVE: u32 = 6;
const TOOLBOX: u32 = 7;

#[derive(Clone, PartialEq, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Draft {
   text: String,
   at:   u64,
}

/// One account's drafts by channel.
struct Drafts {
   account: u64,
   held:    BTreeMap<u64, Draft>,
   unsaved: bool,
   /// Whether the last write was refused.
   refused: bool,
   /// Channels whose draft went since the last write.
   cleared: BTreeSet<u64>,
   /// When the message box of a channel was last seen empty, which Discord's
   /// cache may not know of yet.
   emptied: BTreeMap<u64, u64>,
}

thread_local! {
   static MOUNTED: RefCell<Option<(Node, Mounted)>> = const { RefCell::new(None) };
   static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
   static PRESSES: RefCell<Option<Listener>> = const { RefCell::new(None) };
   /// Of the account in front, and of others with drafts still to be saved.
   static DRAFTS: RefCell<Vec<Drafts>> = const { RefCell::new(Vec::new()) };
   static SAVING: Cell<bool> = const { Cell::new(false) };
   static SHOWN: RefCell<Option<Panel>> = const { RefCell::new(None) };
   /// Counts the reads of channel names, so an older one never replaces a
   /// newer one's.
   static READS: Cell<u64> = const { Cell::new(0) };
}

impl Drafts {
   fn key(account: u64) -> String {
      format!("drafts:{account}")
   }

   fn saved(account: u64) -> BTreeMap<u64, Draft> {
      storage::get(&Self::key(account))
         .and_then(|saved| Value::parse(&saved))
         .map(|saved| {
            saved
               .entries()
               .into_iter()
               .filter_map(|(channel, draft)| {
                  Some((channel.parse().ok()?, Draft::from_json(draft)?))
               })
               .collect()
         })
         .unwrap_or_default()
   }

   fn load(account: u64) -> Self {
      Self {
         account,
         held: Self::saved(account),
         unsaved: false,
         refused: false,
         cleared: BTreeSet::new(),
         emptied: BTreeMap::new(),
      }
   }

   fn write(&self) -> bool {
      let entries = self
         .held
         .iter()
         .map(|(channel, draft)| format!("\"{channel}\":{}", draft.to_json()))
         .collect::<Vec<_>>();
      storage::set(
         &Self::key(self.account),
         &format!("{{{}}}", entries.join(",")),
      )
      .is_ok()
   }

   /// Leaves the drafts unsaved when they can't be written, for the next save.
   fn save(&mut self) {
      if !self.unsaved {
         return;
      }
      let mut written = !self.refused && self.write();
      if !written {
         // Storage that could not be read takes no writes until a read works,
         // which may then bring drafts the first read missed.
         for (channel, draft) in Self::saved(self.account) {
            if !self.cleared.contains(&channel) {
               self.held.entry(channel).or_insert(draft);
            }
         }
         written = self.write();
      }
      self.unsaved = !written;
      self.refused = !written;
      if written {
         self.cleared.clear();
      } else {
         write(Level::Warn, "the drafts were not saved");
      }
   }

   /// Whether this changed what is held.
   fn hold(&mut self, channel: u64, text: &str) -> bool {
      if text.trim().is_empty() {
         self.emptied.insert(channel, now());
         self.cleared.insert(channel);
         return self.held.remove(&channel).is_some();
      }
      if self
         .held
         .get(&channel)
         .is_some_and(|held| held.text == text)
      {
         return false;
      }
      self.held.insert(channel, Draft {
         text: text.to_owned(),
         at:   now(),
      });
      true
   }

   /// Takes in what Discord keeps, where nothing newer is known.
   fn keep(&mut self, stored: Vec<(u64, Draft)>) {
      for (channel, draft) in stored {
         let newer = self
            .held
            .get(&channel)
            .map(|held| held.at)
            .max(self.emptied.get(&channel).copied())
            .is_some_and(|at| at >= draft.at);
         if !newer && !draft.text.trim().is_empty() {
            self.unsaved = true;
            self.held.insert(channel, draft);
         }
      }
   }
}

/// The message box drafts in Discord's cache, by channel. Their keys are the
/// channel and the kind of draft, which is 0 for a channel's own.
async fn stored() -> Vec<(u64, Draft)> {
   let query = "SELECT k, CAST(v AS TEXT) FROM drafts WHERE k LIKE '%:0'";
   let found = match sql(query.to_owned(), Vec::new()).await {
      Ok(found) => found.rows,
      Err(err) => {
         write(
            Level::Info,
            &format!("Discord's own drafts can't be read: {err}"),
         );
         return Vec::new();
      },
   };
   found
      .iter()
      .filter_map(|row| {
         let [Stored::Text(key), Stored::Text(draft)] = row.as_slice() else {
            return None;
         };
         let channel = key.strip_suffix(":0")?.rsplit(':').next()?.parse().ok()?;
         let draft = Value::parse(draft)?;
         Some((channel, Draft {
            text: draft.get("draft")?.text()?,
            at:   draft.get("timestamp_ms")?.unsigned()?,
         }))
      })
      .collect()
}

/// The drafts of the account in front, with what Discord keeps by now.
async fn gather() -> BTreeMap<u64, Draft> {
   let account = current_user();
   let stored = stored().await;
   mine(|drafts| {
      if Some(drafts.account) == account {
         drafts.keep(stored);
      }
      drafts.held.clone()
   })
   .unwrap_or_default()
}

/// Runs `act` on the drafts of the account in front.
fn mine<R>(act: impl FnOnce(&mut Drafts) -> R) -> Option<R> {
   let account = current_user()?;
   DRAFTS.with_borrow_mut(|drafts| {
      drafts.retain(|held| held.unsaved || held.account == account);
      if !drafts.iter().any(|held| held.account == account) {
         drafts.push(Drafts::load(account));
      }
      drafts
         .iter_mut()
         .find(|held| held.account == account)
         .map(act)
   })
}

fn save() {
   DRAFTS.with_borrow_mut(|drafts| drafts.iter_mut().for_each(Drafts::save));
}

/// The channel and text of `draft`, as `get-draft` answers it, but for one of
/// an edit.
fn read(draft: &str) -> Option<(u64, String)> {
   let draft = Value::parse(draft)?;
   if draft.get("editing").and_then(|on| on.boolean()) == Some(true) {
      return None;
   }
   Some((draft.get("channel")?.unsigned()?, draft.get("text")?.text()?))
}

fn in_front() -> Option<(u64, String)> {
   let draft = call(Surface::Composer.name(), ComposerOp::GetDraft.name(), "{}").ok()?;
   read(&draft)
}

/// Whether `text` is one letter more or less than what `channel` holds.
fn typed(channel: u64, text: &str) -> bool {
   let held = mine(|drafts| drafts.held.get(&channel).map(|held| held.text.clone()));
   let held = held.flatten().unwrap_or_default();
   let (short, long) = if held.len() < text.len() {
      (held.as_str(), text)
   } else {
      (text, held.as_str())
   };
   let same = short
      .chars()
      .zip(long.chars())
      .take_while(|(one, other)| one == other)
      .count();
   let rest = |text: &str, from: usize| text.chars().skip(from).collect::<String>();
   !text.is_empty() && rest(short, same) == rest(long, same + 1)
}

/// Takes in what the message box says. It goes from one channel to the next
/// with the text of the next before it says so, so a text no one can have
/// typed counts once the box is known to still be in that channel, or to have
/// gone to one with another text.
async fn follow(draft: &str) -> bool {
   let Some((channel, mut text)) = read(draft) else {
      return false;
   };
   if !typed(channel, &text) {
      sleep(DRAWN_MS).await;
      match in_front() {
         Some((front, now)) if front != channel => {
            if now == text {
               return false;
            }
         },
         Some((_, now)) => text = now,
         None => {},
      }
   }
   take(channel, &text)
}

/// Holds `text` as `channel`'s draft, and whether that is new.
fn take(channel: u64, text: &str) -> bool {
   let changed = mine(|drafts| {
      let changed = drafts.hold(channel, text);
      drafts.unsaved |= changed;
      changed
   }) == Some(true);
   if changed && !SAVING.replace(true) {
      defer(SAVE, 0);
   }
   changed
}

fn log(what: &str, result: Result<(), UiError>) {
   if let Err(err) = result {
      write(Level::Warn, &format!("{what}: {}", err.name()));
   }
}

/// Reads the drafts and their channels' names into the open panel.
async fn refresh() {
   let turn = READS.get() + 1;
   READS.set(turn);
   let entries = places::name(gather().await).await;
   if READS.get() != turn {
      return;
   }
   SHOWN.with_borrow_mut(|shown| {
      if let Some(panel) = shown {
         log("the drafts were not drawn", panel.show(entries));
      }
   });
}

async fn open() {
   if let Some((channel, text)) = in_front() {
      take(channel, &text);
   }
   let turn = READS.get() + 1;
   READS.set(turn);
   let entries = places::name(gather().await).await;
   if READS.get() != turn {
      return;
   }
   drop(SHOWN.take());
   match Panel::open(entries) {
      Ok(panel) => SHOWN.set(Some(panel)),
      Err(err) => {
         write(
            Level::Warn,
            &format!("the panel did not open: {}", err.name()),
         )
      },
   }
}

fn chat_button() -> Result<(Node, Mounted), UiError> {
   let button = Node::create(
      BUTTON,
      &Component::Button(Button {
         label:    "Draft Navigator".to_owned(),
         icon:     Some(Icon::Svg(ICON.to_owned())),
         style:    ButtonStyle::Icon,
         active:   false,
         disabled: false,
      }),
   )?;
   let mounted = mount(Slot::ComposerActions.name(), &button)?;
   Ok((button, mounted))
}

struct DraftNavigator;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, surfaces],
   description: "Search unsent drafts, preview their text, and jump to the channel.",
   version: "1.1.0",
   author: "rot",
   min_sunbird: "2027.01.02.0130",
)]
impl Plugin for DraftNavigator {
   async fn init() -> Result<(), String> {
      define_page(&[
         Field {
            key:         "row:open".to_owned(),
            title:       String::new(),
            description: None,
            kind:        FieldKind::Notice(false),
         },
         Field {
            key:         OPEN.to_owned(),
            title:       "Open Draft Navigator".to_owned(),
            description: Some("primary medium".to_owned()),
            kind:        FieldKind::Basic(Kind::Button(None)),
         },
      ]);
      let listener = listen(
         DRAFT,
         Surface::Composer.name(),
         ComposerKind::DraftChanged.name(),
         "null",
      )
      .map_err(|err| format!("the message box can't be read: {}", err.name()))?;
      LISTENER.set(Some(listener));
      // A host without the toolbox's rows has none to add to.
      let presses = listen(
         TOOLBOX,
         Surface::PluginStore.name(),
         PluginStoreKind::ToolboxPress.name(),
         "null",
      );
      if let Ok(presses) = presses {
         PRESSES.set(Some(presses));
         let _ = call(
            Surface::PluginStore.name(),
            PluginStoreOp::SetToolbox.name(),
            "{\"items\":[{\"id\":\"open\",\"label\":\"Open Draft Navigator\"}]}",
         );
      }
      match chat_button() {
         Ok(button) => MOUNTED.set(Some(button)),
         Err(err) => write(Level::Warn, &format!("no chat bar button: {}", err.name())),
      }
      Ok(())
   }

   async fn deferred(tag: u32, _id: u64) {
      if tag == SAVE {
         sleep(SAVE_MS).await;
         SAVING.set(false);
         save();
      }
   }

   fn leaving() {
      save();
   }

   async fn account_switched(_user: u64) {
      if SHOWN.with_borrow(Option::is_some) {
         refresh().await;
      }
   }

   async fn setting_pressed(key: String) {
      if key == OPEN {
         open().await;
      }
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      if tag == TOOLBOX {
         open().await;
      } else if tag == DRAFT && follow(&payload).await && SHOWN.with_borrow(Option::is_some) {
         refresh().await;
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (BUTTON, Event::Press) => open().await,
         (PANEL, Event::Dismissed) | (CLOSE, Event::Press) => drop(SHOWN.take()),
         (SEARCH, Event::Input(query)) => {
            SHOWN.with_borrow_mut(|shown| {
               if let Some(panel) = shown {
                  log("the drafts were not drawn", panel.search(&query));
               }
            });
         },
         (JUMP.., Event::Press) => {
            let url = SHOWN.with_borrow(|shown| shown.as_ref()?.link(tag - JUMP));
            if let Some(url) = url {
               log("the channel did not open", open_url(&url));
               drop(SHOWN.take());
            }
         },
         _ => {},
      }
   }
}
