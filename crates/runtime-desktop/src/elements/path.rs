//! An element's path: the names on the window's ID stack, with a level for
//! each container being laid out that has no name of its own.

use std::{
   cell::RefCell,
   slice,
};

use phoenix_sigs::locate::elements::IdStack;
use phoenix_themes::elements::selector::{
   Level,
   NameSet,
};

use phoenix_hook::image::Image;

use crate::gpui::SharedString;

/// The longest name read.
const LONGEST: usize = 512;
/// What the type name of Discord's text component ends in.
pub const TEXT: &[u8] = b"::components::text::Text";
/// The ID the `Div` of such a text gets while accessibility is on, and only
/// then. It is left out, for a text to be the same element either way.
const TEXT_ID: &[u8] = b"mana-text";

/// Where an `ElementId` holds a name, and where a static name can be.
#[derive(Clone, Copy)]
pub struct Names {
   /// The variants that start with a name: `ElementLayout::names`.
   variants: [(u8, usize); 2],
   /// The start and end of each segment of Discord's image, where a
   /// `&'static str` lies.
   segments: &'static [(usize, usize)],
}

impl Names {
   pub fn new(variants: [(u8, usize); 2], image: &Image<'_>) -> Self {
      let segments = image
         .segments
         .iter()
         .map(|segment| (segment.addr, segment.addr + segment.bytes.len()));
      Self {
         variants,
         // Once per run, for the run.
         segments: segments.collect::<Vec<_>>().leak(),
      }
   }

   /// Whether `len` bytes at `ptr` lie inside one segment of the image.
   pub fn in_image(&self, ptr: *const u8, len: usize) -> bool {
      let (start, end) = (ptr.addr(), ptr.addr().saturating_add(len));
      self
         .segments
         .iter()
         .any(|&(from, to)| from <= start && end <= to)
   }
}

/// The window's ID stack, its entries' bytes.
#[derive(Clone, Copy)]
pub struct Stack<'a> {
   bytes: &'a [u8],
   entry: usize,
   names: &'a Names,
   /// It ended in a [`TEXT_ID`].
   text:  bool,
}

impl<'a> Stack<'a> {
   fn read(bytes: &'a [u8], entry: usize, names: &'a Names) -> Self {
      let mut stack = Self {
         bytes,
         entry,
         names,
         text: false,
      };
      if let Some(last) = stack.len().checked_sub(1)
         && stack.is_text_id(last)
      {
         stack.bytes = &bytes[..last * entry];
         stack.text = true;
      }
      stack
   }

   /// The ID stack of `window`, laid out as `at` says.
   ///
   /// # Safety
   /// `window` is the live `Window` Discord is laying out or painting in.
   pub unsafe fn of(window: *const u8, at: &IdStack, names: &'a Names) -> Option<Self> {
      // SAFETY: the caller's live window, `at` decoded from the code that
      // pushes and pops this stack.
      unsafe {
         let capacity = window.add(at.capacity).cast::<usize>().read_unaligned();
         let (data, len) = if capacity > at.inline {
            let heap = window.add(at.data).cast::<[usize; 2]>().read_unaligned();
            (heap[0] as *const u8, heap[1])
         } else {
            (window.add(at.data), capacity)
         };
         (!data.is_null() && len <= 256)
            .then(|| Self::read(slice::from_raw_parts(data, len * at.entry), at.entry, names))
      }
   }

   /// A stack of the one ID at `id`.
   ///
   /// # Safety
   /// `id` is a live `ElementId`.
   #[cfg(x86_desktop)]
   pub const unsafe fn of_one(id: *const u8, at: &IdStack, names: &'a Names) -> Self {
      Self {
         // SAFETY: the caller's `ElementId`, as many bytes as one takes there.
         bytes: unsafe { slice::from_raw_parts(id, at.entry) },
         entry: at.entry,
         names,
         text: false,
      }
   }

   /// Whether the ID of the `Div` laid out now is one left out.
   pub const fn is_text(&self) -> bool {
      self.text
   }

   fn is_text_id(&self, index: usize) -> bool {
      self.entry_name(index) == Some(TEXT_ID)
         && index
            .checked_sub(1)
            .and_then(|above| self.entry_name(above))
            .is_some_and(|name| name.ends_with(TEXT))
   }

   pub const fn len(&self) -> usize {
      self.bytes.len() / self.entry
   }

   /// The number beside the name of the last entry, where it has both.
   #[cfg(x86_desktop)]
   pub fn number(&self) -> Option<usize> {
      let last = self.len().checked_sub(1)?;
      let entry = self.bytes.get(last * self.entry..)?;
      let numbered = |&(tag, at): &(u8, usize)| tag == entry[0] && at >= 2 * size_of::<usize>();
      self.names.variants.iter().find(|variant| numbered(variant))?;
      let word = entry.get(size_of::<usize>()..2 * size_of::<usize>())?;
      Some(usize::from_ne_bytes(word.try_into().ok()?))
   }

   /// The name of entry `index`, if it has one that is not left out.
   pub fn name(&self, index: usize) -> Option<&'a [u8]> {
      self
         .entry_name(index)
         .filter(|&name| name != TEXT_ID || !self.is_text_id(index))
   }

   /// The name entry `index` holds: a `SharedString` whose tag, length and
   /// place make sense, else none.
   fn entry_name(&self, index: usize) -> Option<&'a [u8]> {
      let entry = self.bytes.get(index * self.entry..(index + 1) * self.entry)?;
      let (_, at) = self.names.variants.into_iter().find(|&(tag, at)| {
         entry[0] == tag && at + size_of::<SharedString>() <= entry.len()
      })?;
      // SAFETY: 24 bytes of the entry, checked above.
      let (ptr, len) = unsafe { SharedString::text_at(entry[at..].as_ptr()) }?;
      let fits = match entry[at] {
         SharedString::STATIC => self.names.in_image(ptr, len) || crate::gpui::interned(ptr, len),
         _ => true,
      };
      // SAFETY: the `SharedString`'s own bytes while its entry is on the
      // stack, the window's ID stack holding the ID that owns them: a static
      // name's inside Discord's image, checked above, an `Arc`'s after the
      // counts its non-null, aligned pointer leads to, an inline one's in the
      // entry. A pointer a build moved is the risk `ElementLayout::names`
      // guards against.
      (fits && (1..=LONGEST).contains(&len)).then(|| unsafe { slice::from_raw_parts(ptr, len) })
   }

   /// Every aligned word of the entries, for a number an ID carries.
   pub fn words(&self) -> impl Iterator<Item = u64> + 'a {
      self
         .bytes
         .as_chunks()
         .0
         .iter()
         .map(|&word| u64::from_ne_bytes(word))
   }

   pub fn names(&self, from: usize) -> impl Iterator<Item = &'a [u8]> + '_ {
      (from..self.len()).filter_map(|index| self.name(index))
   }
}

/// One container whose layout is under way on this thread.
#[derive(Clone, Copy, Default)]
pub struct Frame {
   /// The stack's length with this container's own entries on it.
   pub id_len: usize,
   /// Its own ID has a name, the last entry.
   pub named:  bool,
   /// Its place among its parent's children, and their number.
   pub place:  Option<(u32, u32)>,
   /// The `Div`, whose children are read for their places.
   pub div:    usize,
   /// Every name on its path.
   pub names:  NameSet,
   /// How many children were added first, a background image and a
   /// `::before`, and last, an `::after`.
   pub added:  [usize; 2],
   /// The height Discord gave it, as [`Level::height`].
   pub height: Option<u32>,
}

/// The deepest path read.
pub const DEEPEST: usize = 128;

thread_local! {
   /// The containers being laid out, outermost first: the chain of ancestors
   /// back to where this layout pass began.
   pub static FRAMES: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
}

/// The path of the container whose frame is the last of `frames`: the names
/// each frame's entries cover, a level for a frame without one, each at the
/// frame's place. `None` if it is deeper than [`DEEPEST`].
pub fn read<'a>(
   frames: &[Frame],
   stack: Stack<'a>,
   levels: &mut [Level<'a>; DEEPEST],
) -> Option<usize> {
   #[cfg(test)]
   tests::READS.set(tests::READS.get() + 1);
   let (mut count, mut start) = (0, 0);
   for frame in frames {
      let end = frame.id_len.clamp(start, stack.len());
      let own = frame.named.then(|| end.checked_sub(1)).flatten();
      let named = (start..end).filter_map(|index| Some((stack.name(index)?, Some(index) == own)));
      let unnamed = (!frame.named && frame.id_len != 0).then_some((&[][..], true));
      for (name, container) in named.chain(unnamed) {
         *levels.get_mut(count)? = Level {
            name,
            place: frame.place,
            container,
            height: frame.height.filter(|_| container),
            ..Level::EMPTY
         };
         count += 1;
      }
      start = end;
   }
   Some(count)
}

#[cfg(test)]
pub mod tests {
   use std::cell::Cell;

   use super::*;

   thread_local! {
      /// Counts the paths read.
      pub static READS: Cell<usize> = const { Cell::new(0) };
   }

   pub const ENTRY: usize = 40;

   pub const NAMES: Names = Names {
      variants: [(2, 8), (5, 16)],
      segments: &[(0, usize::MAX)],
   };

   impl<'a> Stack<'a> {
      pub fn new(bytes: &'a [u8]) -> Self {
         Self::read(bytes, ENTRY, &NAMES)
      }
   }

   /// An ID stack of these entries, `None` for an ID without a name.
   pub fn stack(names: &[Option<&'static str>]) -> Vec<u8> {
      let mut bytes = vec![0u8; names.len() * ENTRY];
      for (entry, name) in bytes.chunks_mut(ENTRY).zip(names) {
         let Some(name) = name else {
            entry[0] = 1;
            continue;
         };
         entry[0] = 2;
         let string = SharedString::from_static(name);
         entry[8] = string.tag;
         entry[16..24].copy_from_slice(&(string.ptr as usize).to_ne_bytes());
         entry[24..32].copy_from_slice(&string.len.to_ne_bytes());
      }
      bytes
   }

   #[test]
   fn a_path_has_the_names_and_a_level_for_each_unnamed_container() {
      let bytes = stack(&[Some("app"), Some("mana::Avatar"), Some("face"), None]);
      let stack = Stack::new(&bytes);
      let frames = [
         Frame {
            id_len: 1,
            named: true,
            ..Frame::default()
         },
         Frame {
            id_len: 1,
            place: Some((2, 3)),
            ..Frame::default()
         },
         Frame {
            id_len: 3,
            named: true,
            place: Some((1, 1)),
            ..Frame::default()
         },
      ];
      let mut levels = [Level::EMPTY; DEEPEST];
      let count = read(&frames, stack, &mut levels).expect("path");
      let names = levels[..count]
         .iter()
         .map(|level| (String::from_utf8_lossy(level.name).into_owned(), level.container))
         .collect::<Vec<_>>();
      assert_eq!(names, [
         ("app".to_owned(), true),
         (String::new(), true),
         ("mana::Avatar".to_owned(), false),
         ("face".to_owned(), true),
      ]);
      assert_eq!(levels[1].place, Some((2, 3)));
      assert_eq!(stack.name(3), None, "an ID without a name");
   }

   /// Accessibility gives the `Div` of a text an ID, which no rule is to see.
   #[test]
   fn the_id_accessibility_gives_a_text_is_left_out() {
      let text = Some("mana::components::text::Text");
      let seen = |names: &[Option<&'static str>]| {
         let bytes = stack(names);
         let stack = Stack::new(&bytes);
         let names = stack
            .names(0)
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect::<Vec<_>>();
         (names, stack.len(), stack.is_text())
      };
      let (names, len, _) = seen(&[Some("header"), text]);
      assert_eq!(seen(&[Some("header"), text, Some("mana-text")]), (names, len, true));
      let (names, len, given) = seen(&[text, Some("mana-text"), Some("link")]);
      assert_eq!((&names[1..], len, given), (&["link".to_owned()][..], 3, false));
      let roll = seen(&[Some("HoverRoll"), Some("mana-text")]);
      assert_eq!((roll.0.len(), roll.1, roll.2), (2, 2, false), "one that always has it");
   }
}
