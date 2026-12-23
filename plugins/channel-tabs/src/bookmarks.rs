//! The bookmarks and their folders.

use sunbird_sdk::{
   FromJson,
   ToJson,
};

use crate::tabs::{
   Tab,
   page,
};

/// A folder's color until another is picked.
pub const BLACK: &str = "#000";
/// The ids of a folder's bookmarks follow the folder's.
const STEP: u32 = 1000;

/// A bookmark, or a folder of them.
#[derive(Clone, Debug, Default, PartialEq, Eq, FromJson, ToJson)]
pub struct Bookmark {
   #[json(default, rename = "channelId")]
   pub channel: String,
   #[json(default, rename = "guildId")]
   pub guild:   String,
   #[json(default)]
   pub name:    String,
   #[json(default)]
   pub folder:  bool,
   #[json(default)]
   pub inside:  Vec<Entry>,
   #[json(default, rename = "iconColor")]
   pub color:   String,
   #[json(default, rename = "iconName")]
   pub icon:    Option<String>,
   #[json(default)]
   pub open:    bool,
}

/// A bookmark in a folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, FromJson, ToJson)]
pub struct Entry {
   #[json(rename = "channelId")]
   pub channel: String,
   #[json(rename = "guildId")]
   pub guild:   String,
   #[json(default)]
   pub name:    String,
}

impl Entry {
   fn alone(self) -> Bookmark {
      Bookmark {
         channel: self.channel,
         guild: self.guild,
         name: self.name,
         ..Bookmark::default()
      }
   }

   pub fn tab(&self) -> Tab {
      Tab::at(&self.guild, &self.channel)
   }
}

#[derive(Default, FromJson, ToJson)]
pub struct Bookmarks {
   #[json(default)]
   pub list: Vec<Bookmark>,
}

/// Where a bookmark is: its place, and its place in the folder there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot(pub usize, pub Option<usize>);

impl Spot {
   pub fn id(self) -> u32 {
      let at = |at: usize| u32::try_from(at + 1).unwrap_or(0);
      at(self.0) * STEP + self.1.map_or(0, at)
   }

   pub fn of(id: u32) -> Option<Self> {
      let at = usize::try_from((id / STEP).checked_sub(1)?).ok()?;
      let inside = (id % STEP)
         .checked_sub(1)
         .and_then(|inside| usize::try_from(inside).ok());
      Some(Self(at, inside))
   }
}

impl Bookmarks {
   pub fn folder(&self, at: usize) -> Option<&Bookmark> {
      self.list.get(at).filter(|bookmark| bookmark.folder)
   }

   pub fn folder_mut(&mut self, at: usize) -> Option<&mut Bookmark> {
      self.list.get_mut(at).filter(|bookmark| bookmark.folder)
   }

   /// The bookmark at `spot`, none for a folder.
   pub fn entry(&self, spot: Spot) -> Option<Entry> {
      let held = self.list.get(spot.0)?;
      match spot.1 {
         Some(inside) => held.inside.get(inside).cloned(),
         None if held.folder => None,
         None => {
            Some(Entry {
               channel: held.channel.clone(),
               guild:   held.guild.clone(),
               name:    held.name.clone(),
            })
         },
      }
   }

   pub fn find(&self, channel: &str) -> Option<Spot> {
      self.list.iter().enumerate().find_map(|(at, bookmark)| {
         if bookmark.folder {
            let inside = bookmark
               .inside
               .iter()
               .position(|entry| entry.channel == channel)?;
            return Some(Spot(at, Some(inside)));
         }
         (bookmark.channel == channel).then_some(Spot(at, None))
      })
   }

   pub fn add(&mut self, entry: Entry, folder: Option<usize>) {
      match folder.and_then(|at| self.folder_mut(at)) {
         Some(folder) => folder.inside.push(entry),
         None => self.list.push(entry.alone()),
      }
   }

   pub fn add_folder(&mut self, name: &str, color: &str, icon: Option<String>) -> usize {
      let name = name.trim();
      self.list.push(Bookmark {
         name: if name.is_empty() { "Folder" } else { name }.to_owned(),
         folder: true,
         color: color.to_owned(),
         icon,
         ..Bookmark::default()
      });
      self.list.len() - 1
   }

   /// Takes the bookmark at `spot` out, or a whole folder.
   pub fn remove(&mut self, spot: Spot) -> Option<Entry> {
      let entry = self.entry(spot);
      match spot.1 {
         Some(inside) => {
            entry.as_ref()?;
            self.list.get_mut(spot.0)?.inside.remove(inside);
         },
         None if spot.0 < self.list.len() => {
            self.list.remove(spot.0);
         },
         None => {},
      }
      entry
   }

   /// Moves what is at `from` to where `to` is, in the row or in one folder.
   pub fn shift(&mut self, from: Spot, to: Spot) {
      match (from.1, to.1) {
         (None, _) if from.0 < self.list.len() && to.0 < self.list.len() => {
            let held = self.list.remove(from.0);
            self.list.insert(to.0, held);
         },
         (Some(inside), Some(place)) if from.0 == to.0 => {
            if let Some(folder) = self.folder_mut(from.0)
               && inside < folder.inside.len()
               && place < folder.inside.len()
            {
               let held = folder.inside.remove(inside);
               folder.inside.insert(place, held);
            }
         },
         _ => {},
      }
   }

   /// Moves the bookmark at `from` into the folder at `folder`, or out onto the
   /// row.
   pub fn file(&mut self, from: Spot, folder: Option<usize>) {
      if from.1.is_some() && folder == Some(from.0) {
         return;
      }
      if self.entry(from).is_none() || folder.is_some_and(|at| self.folder(at).is_none()) {
         return;
      }
      let Some(entry) = self.remove(from) else {
         return;
      };
      // Taking a bookmark off the row moves the folders after it.
      let folder = folder.map(|at| {
         if from.1.is_none() && at > from.0 {
            at - 1
         } else {
            at
         }
      });
      self.add(entry, folder);
   }

   pub fn rename(&mut self, spot: Spot, name: String) {
      let Some(held) = self.list.get_mut(spot.0) else {
         return;
      };
      match spot.1 {
         Some(inside) => {
            if let Some(entry) = held.inside.get_mut(inside) {
               entry.name = name;
            }
         },
         None => held.name = name,
      }
   }
}

/// What a bookmark is called when it has no name of its own.
pub fn placeholder(channel: &str, named: Option<String>) -> String {
   if let Some((_, name, ..)) = page(channel) {
      return (*name).to_owned();
   }
   if channel.starts_with("__") {
      return "Special Page".to_owned();
   }
   named.unwrap_or_else(|| "Bookmark".to_owned())
}

#[cfg(test)]
mod tests {
   use super::*;

   fn entry(channel: &str) -> Entry {
      Entry {
         channel: channel.to_owned(),
         guild:   "1".to_owned(),
         name:    channel.to_owned(),
      }
   }

   #[test]
   fn a_spot_is_read_back_from_its_id() {
      for spot in [Spot(0, None), Spot(4, Some(0)), Spot(12, Some(30))] {
         assert_eq!(Spot::of(spot.id()), Some(spot));
      }
      assert_eq!(Spot::of(7), None);
   }

   #[test]
   fn a_bookmark_moves_into_a_folder_and_out() {
      let mut marks = Bookmarks::default();
      marks.add(entry("a"), None);
      let folder = marks.add_folder("  ", BLACK, None);
      assert_eq!(marks.list[folder].name, "Folder");
      marks.file(Spot(0, None), Some(folder));
      assert_eq!(marks.find("a"), Some(Spot(0, Some(0))));
      marks.file(Spot(0, Some(0)), None);
      assert_eq!(marks.find("a"), Some(Spot(1, None)));
      marks.shift(Spot(1, None), Spot(0, None));
      assert_eq!(marks.find("a"), Some(Spot(0, None)));
   }
}
