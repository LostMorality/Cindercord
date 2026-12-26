//! The open tabs: which there are, which one is picked, and the ones closed
//! before.

use sunbird_sdk::{
   FromJson,
   ToJson,
};

/// The guild of a DM or a page of its own.
pub const HOME: &str = "@me";
pub const FRIENDS: &str = "__friends__";

/// Pages that are not channels: the id a tab holds, the name, the icon and the
/// address.
pub const PAGES: [(&str, &str, &str, &str); 9] = [
   ("__quests__", "Quests", "Quests", "/quest-home"),
   (
      "__message-requests__",
      "Message Requests",
      "Envelope",
      "/message-requests",
   ),
   (FRIENDS, "Friends", "Friends", "/channels/@me"),
   ("__shop__", "Shop", "Shop", "/shop"),
   ("__library__", "Library", LIBRARY, "/library"),
   ("__discovery__", "Discovery", "Compass", "/discovery"),
   ("__nitro__", "Nitro", "NitroWheel", "/store"),
   ("__icymi__", "ICYMI", "Flash", "/icymi"),
   (
      "__activity__",
      "Activity",
      "CirclePlay",
      "/channels/@me/activity",
   ),
];

const LIBRARY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" d="M3 3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v18a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V3zm2 1v16h10V4H5zm13-1h2a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1h-2V3zm0 2v12h1V5h-1z"/></svg>"#;

/// The most closed tabs kept for reopening.
const MAX_CLOSED: usize = 50;

pub fn page(
   channel: &str,
) -> Option<&'static (&'static str, &'static str, &'static str, &'static str)> {
   PAGES.iter().find(|(id, ..)| *id == channel)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, FromJson, ToJson)]
pub struct Tab {
   #[json(default)]
   pub id:      u32,
   #[json(rename = "guildId")]
   pub guild:   String,
   #[json(rename = "channelId")]
   pub channel: String,
   #[json(default)]
   pub compact: bool,
   #[json(default, rename = "messageId")]
   pub message: Option<String>,
}

impl Tab {
   pub fn at(guild: &str, channel: &str) -> Self {
      Self {
         guild: if guild.is_empty() { HOME } else { guild }.to_owned(),
         channel: channel.to_owned(),
         ..Self::default()
      }
   }

   pub fn shows(&self, other: &Self) -> bool {
      self.guild == other.guild && self.channel == other.channel
   }

   /// The address Discord opens it by.
   pub fn address(&self) -> String {
      if let Some((.., path)) = page(&self.channel) {
         return format!("discord://-{path}");
      }
      let place = format!("discord://-/channels/{}/{}", self.guild, self.channel);
      match &self.message {
         Some(message) => format!("{place}/{message}"),
         None => place,
      }
   }
}

/// What the settings say about opening tabs.
#[derive(Clone, Copy, Default)]
#[expect(
   clippy::struct_excessive_bools,
   reason = "each is a setting of its own"
)]
pub struct Rules {
   pub one_per_server: bool,
   /// None at 0.
   pub most:           usize,
   pub compact:        bool,
   pub existing:       bool,
   pub create:         bool,
   pub rapid:          bool,
   /// In milliseconds.
   pub rapid_within:   u64,
}

#[derive(Default)]
pub struct Tabs {
   pub open:    Vec<Tab>,
   pub closed:  Vec<Tab>,
   pub current: u32,
   history:     Vec<u32>,
   next:        u32,
   last_move:   u64,
}

impl Tabs {
   pub fn index(&self, id: u32) -> Option<usize> {
      self.open.iter().position(|tab| tab.id == id)
   }

   pub fn get(&self, id: u32) -> Option<&Tab> {
      self.open.iter().find(|tab| tab.id == id)
   }

   pub fn picked(&mut self) -> Option<&mut Tab> {
      let current = self.current;
      self.open.iter_mut().find(|tab| tab.id == current)
   }

   fn push(&mut self, mut tab: Tab) -> u32 {
      tab.id = self.next;
      self.next += 1;
      let id = tab.id;
      self.open.push(tab);
      id
   }

   /// Starts over with `tabs`, the one at `picked` picked.
   pub fn restore(&mut self, tabs: Vec<Tab>, picked: usize) {
      *self = Self {
         next: self.next,
         ..Self::default()
      };
      for tab in tabs {
         self.push(tab);
      }
      if let Some(tab) = self.open.get(picked).or_else(|| self.open.first()) {
         self.current = tab.id;
         self.history.push(tab.id);
      }
   }

   /// Picks tab `id`. Returns where to go for it, with its message only the
   /// first time.
   pub fn pick(&mut self, id: u32) -> Option<Tab> {
      let at = self.index(id)?;
      self.current = id;
      self.history.push(id);
      let tab = self.open.get_mut(at)?;
      let there = tab.clone();
      tab.message = None;
      Some(there)
   }

   /// Opens a tab at the place of `tab`. Returns where to go when that changed.
   pub fn create(
      &mut self,
      mut tab: Tab,
      switch: bool,
      compact: Option<bool>,
      anyway: bool,
      rules: &Rules,
   ) -> Option<Tab> {
      tab.compact = compact.unwrap_or(rules.compact);
      let same_server = (rules.one_per_server && !anyway && tab.guild != HOME)
         .then(|| {
            self
               .open
               .iter()
               .find(|open| open.guild == tab.guild)
               .map(|open| open.id)
         })
         .flatten();
      if let Some(id) = same_server {
         self.fill(id, tab);
         return switch.then(|| self.pick(id)).flatten();
      }
      if rules.most > 0 && self.open.len() >= rules.most {
         let id = self.current;
         self.fill(id, tab);
         return self.pick(id);
      }
      let id = self.push(tab);
      switch.then(|| self.pick(id)).flatten()
   }

   fn fill(&mut self, id: u32, mut with: Tab) {
      if let Some(at) = self.index(id) {
         with.id = id;
         self.open[at] = with;
      }
   }

   /// Closes tab `id`, never the last. Returns where to go when it was the
   /// picked one.
   pub fn close(&mut self, id: u32) -> Option<Tab> {
      if self.open.len() <= 1 {
         return None;
      }
      let at = self.index(id)?;
      let gone = self.open.remove(at);
      self.remember([gone]);
      if self.current != id {
         self.history.retain(|held| *held != id);
         return None;
      }
      self.history.retain(|held| *held != id);
      let next = self
         .history
         .iter()
         .rev()
         .copied()
         .find(|held| self.index(*held).is_some())
         .or_else(|| {
            self
               .open
               .get(at)
               .or_else(|| self.open.first())
               .map(|tab| tab.id)
         })?;
      self.history.retain(|held| *held != next);
      self.pick(next)
   }

   fn remember(&mut self, tabs: impl IntoIterator<Item = Tab>) {
      self.closed.extend(tabs);
      let over = self.closed.len().saturating_sub(MAX_CLOSED);
      self.closed.drain(..over);
   }

   /// Keeps only the tabs `keep` says yes to, by place.
   fn close_unless(&mut self, keep: impl Fn(usize) -> bool) {
      let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.open)
         .into_iter()
         .enumerate()
         .partition(|(at, _)| keep(*at));
      self.open = kept.into_iter().map(|(_, tab)| tab).collect();
      self.remember(gone.into_iter().rev().map(|(_, tab)| tab));
      let open = self.open.iter().map(|tab| tab.id).collect::<Vec<_>>();
      self.history.retain(|id| open.contains(id));
   }

   pub fn close_others(&mut self, id: u32) -> Option<Tab> {
      let at = self.index(id)?;
      self.close_unless(|other| other == at);
      self.history.clear();
      if self.current == id {
         self.history.push(id);
         return None;
      }
      self.pick(id)
   }

   pub fn close_right(&mut self, id: u32) -> Option<Tab> {
      let at = self.index(id)?;
      self.close_unless(|other| other <= at);
      if self.index(self.current).is_some() {
         return None;
      }
      self.pick(id)
   }

   pub fn close_left(&mut self, id: u32) -> Option<Tab> {
      let at = self.index(id)?;
      self.close_unless(|other| other >= at);
      if self.index(self.current).is_some() {
         return None;
      }
      self.pick(id)
   }

   pub fn reopen(&mut self, rules: &Rules) -> Option<Tab> {
      let tab = self.closed.pop()?;
      let compact = tab.compact;
      self.create(tab, true, Some(compact), false, rules)
   }

   /// The tab after or before the picked one, around the ends.
   pub fn beside(&self, forward: bool) -> Option<u32> {
      let at = self.index(self.current)?;
      let count = self.open.len();
      let to = if forward { at + 1 } else { at + count - 1 } % count;
      self.open.get(to).map(|tab| tab.id)
   }

   pub fn shift(&mut self, id: u32, to: u32) {
      if let (Some(from), Some(to)) = (self.index(id), self.index(to)) {
         let tab = self.open.remove(from);
         self.open.insert(to, tab);
      }
   }

   /// Discord moved to `place` on its own at `now`. The page is open already,
   /// so this only changes which tab shows it.
   pub fn moved(&mut self, place: &Tab, now: u64, rules: &Rules) {
      if self.open.is_empty() {
         self.restore(vec![place.clone()], 0);
         return;
      }
      if self
         .picked()
         .is_some_and(|tab| tab.channel == place.channel)
      {
         return;
      }
      let there = self
         .open
         .iter()
         .find(|tab| tab.channel == place.channel && tab.guild == place.guild)
         .map(|tab| tab.id);
      if rules.existing
         && let Some(id) = there
      {
         self.pick(id);
         return;
      }
      if rules.create {
         let quick = now.saturating_sub(self.last_move) < rules.rapid_within;
         self.last_move = now;
         if !(quick && rules.rapid) {
            match there {
               Some(id) => self.pick(id),
               None => self.create(place.clone(), true, None, false, rules),
            };
            return;
         }
      }
      if let Some(tab) = self.picked() {
         tab.guild.clone_from(&place.guild);
         tab.channel.clone_from(&place.channel);
         tab.message = None;
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn some(channels: &[&str]) -> Tabs {
      let mut tabs = Tabs::default();
      tabs.restore(
         channels
            .iter()
            .map(|channel| Tab::at("1", channel))
            .collect(),
         0,
      );
      tabs
   }

   fn channels(tabs: &Tabs) -> Vec<&str> {
      tabs.open.iter().map(|tab| tab.channel.as_str()).collect()
   }

   #[test]
   fn the_last_tab_stays() {
      let mut tabs = some(&["a"]);
      assert_eq!(tabs.close(tabs.current), None);
      assert_eq!(channels(&tabs), ["a"]);
   }

   #[test]
   fn closing_goes_back_to_the_tab_picked_before() {
      let mut tabs = some(&["a", "b", "c"]);
      tabs.pick(2);
      assert_eq!(tabs.close(2).map(|tab| tab.channel).as_deref(), Some("a"));
      assert_eq!(tabs.current, 0);
      assert_eq!(
         tabs
            .reopen(&Rules::default())
            .map(|tab| tab.channel)
            .as_deref(),
         Some("c")
      );
      assert_eq!(channels(&tabs), ["a", "b", "c"]);
   }

   #[test]
   fn moving_replaces_the_picked_tab_unless_told_otherwise() {
      let mut tabs = some(&["a", "b"]);
      tabs.moved(&Tab::at("1", "c"), 0, &Rules::default());
      assert_eq!(channels(&tabs), ["c", "b"]);
      let rules = Rules {
         existing: true,
         ..Rules::default()
      };
      tabs.moved(&Tab::at("1", "b"), 0, &rules);
      assert_eq!((channels(&tabs), tabs.current), (vec!["c", "b"], 1));
      let rules = Rules {
         create: true,
         rapid: true,
         rapid_within: 3000,
         ..Rules::default()
      };
      tabs.moved(&Tab::at("1", "d"), 9000, &rules);
      tabs.moved(&Tab::at("1", "e"), 9500, &rules);
      assert_eq!(channels(&tabs), ["c", "b", "e"]);
   }

   #[test]
   fn a_server_keeps_one_tab_and_the_most_is_kept() {
      let mut tabs = some(&["a"]);
      let rules = Rules {
         one_per_server: true,
         ..Rules::default()
      };
      tabs.create(Tab::at("1", "b"), true, None, false, &rules);
      assert_eq!(channels(&tabs), ["b"]);
      tabs.create(Tab::at("1", "c"), false, None, true, &rules);
      assert_eq!((channels(&tabs), tabs.current), (vec!["b", "c"], 0));
      let rules = Rules {
         most: 2,
         ..Rules::default()
      };
      tabs.create(Tab::at("2", "d"), true, None, false, &rules);
      assert_eq!(channels(&tabs), ["d", "c"]);
   }

   #[test]
   fn closing_a_side_keeps_the_rest() {
      let mut tabs = some(&["a", "b", "c", "d"]);
      assert_eq!(
         tabs.close_left(1).map(|tab| tab.channel).as_deref(),
         Some("b")
      );
      tabs.close_right(2);
      assert_eq!(channels(&tabs), ["b", "c"]);
      assert_eq!(tabs.beside(false), Some(2));
      tabs.shift(2, 1);
      assert_eq!(channels(&tabs), ["c", "b"]);
      tabs.close_others(2);
      assert_eq!((channels(&tabs), tabs.current), (vec!["c"], 2));
   }
}
