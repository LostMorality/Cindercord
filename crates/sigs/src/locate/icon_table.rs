//! Mana's icon table, which every icon Discord draws by number is read from.
//!
//! An icon is a `u16` that indexes a static list of `(name, layers, .., size)`
//! entries. Discord reaches the list through one static `&[Icon]` and checks
//! the index against its length, so a longer copy in that slice gives new
//! numbers a picture.
//!
//! ```text
//! slice: { ptr, len } -> [ { name: &str, layers: &[Layer], .. }, .. ]
//!                                         Layer { tint, path: &str, .. }
//! ```
//!
//! One small function, an icon's path by its number, has the list's own
//! address in it and checks nothing, so a new number would read past the end.
//! [`Direct`] has it take the address out of the slice too.

use phoenix_hook::{
   arm64::{
      Insn,
      code_refs,
      decode,
   },
   image::Image,
};

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
      op::decode_head,
   },
   locate::{
      hookable,
      menu::icon_names,
   },
   one,
};

/// Where the table is and what its entries look like.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IconTable {
   /// The list's own `&[Icon]`.
   pub slice:     usize,
   /// The entries it holds.
   pub len:       usize,
   /// An entry's size. Its name comes first, its layers' slice right after.
   pub entry:     usize,
   /// A layer's size. Its tint comes first.
   pub layer:     usize,
   /// Its path in a layer.
   pub path:      usize,
   /// The tint tag whose next `u32` is a `0xRRGGBBAA` color. `None` when no
   /// icon of the build has one.
   pub color_tag: Option<u32>,
   /// The drawing's width and height in an entry, right after the four edges
   /// of what it fills.
   pub view:      usize,
   /// Where code reads the list past the slice.
   pub direct:    Direct,
}

/// The load of the list's address in the one function that indexes the list
/// itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Direct {
   pub at:   usize,
   /// The same instructions reading that address out of the slice, which says
   /// the same until the slice is given another list.
   pub code: Vec<u8>,
}

/// The size every icon is drawn at.
pub const VIEW: f32 = 24.0;

/// An icon whose name no other string of the build starts with.
const KNOWN: &str = "CircleCheck";
/// An entry's and a layer's largest size.
const ENTRY_MAX: usize = 0x80;
/// The name's and then the layers' place in an entry.
pub const NAME: usize = 0;
pub const LAYERS: usize = 0x10;

fn text<'a>(image: &'a Image<'_>, at: usize) -> Option<&'a str> {
   let len = image
      .read_usize(at.checked_add(8)?)
      .filter(|len| (1..=96).contains(len))?;
   std::str::from_utf8(image.read(image.read_usize(at)?, len)?).ok()
}

/// The table the icons `names`, in id order, are drawn from.
pub fn icon_table(ix: &Index<'_>, names: &[String]) -> Found<IconTable> {
   let image = ix.image;
   let id = names
      .binary_search_by(|probe| probe.as_str().cmp(KNOWN))
      .map_err(|_| format!("no {KNOWN} icon"))?;
   let file = format!("icons/{KNOWN}.svg");
   let second = format!("icons/{KNOWN}.secondary.svg");
   let mut found = Vec::new();
   for path in image.find_data(file.as_bytes()) {
      for held in image.pointers_to(path) {
         if image.read_usize(held + 8) != Some(file.len()) {
            continue;
         }
         for path_at in (0..0x40).step_by(8) {
            let Some(layers) = held.checked_sub(path_at) else {
               continue;
            };
            for slice in image.pointers_to(layers) {
               let Some(entry) = slice.checked_sub(LAYERS) else {
                  continue;
               };
               if text(image, entry + NAME) != Some(KNOWN) {
                  continue;
               }
               let Some(layer) = (path_at + 0x10..ENTRY_MAX)
                  .step_by(8)
                  .find(|size| text(image, held + size) == Some(second.as_str()))
               else {
                  continue;
               };
               let holds = |at: Option<usize>, id: Option<usize>| {
                  id.and_then(|id| names.get(id))
                     .zip(at)
                     .is_some_and(|(name, at)| text(image, at + NAME) == Some(name.as_str()))
               };
               let Some(size) = (0x20..ENTRY_MAX)
                  .step_by(8)
                  .find(|size| {
                     holds(entry.checked_add(*size), id.checked_add(1))
                        && holds(entry.checked_sub(*size), id.checked_sub(1))
                  })
               else {
                  continue;
               };
               if let Some(table) = entry.checked_sub(id * size) {
                  found.push((table, size, layer, path_at));
               }
            }
         }
      }
   }
   found.sort_unstable();
   found.dedup();
   let &[(table, entry, layer, path)] = found.as_slice() else {
      return Err(format!("{} icon tables", found.len()));
   };
   let slices = image
      .pointers_to(table)
      .into_iter()
      .filter(|&slice| image.read_usize(slice + 8) == Some(names.len()))
      .collect::<Vec<_>>();
   let slice = one("icon table slices", &slices)?;
   let table_layout = IconTable {
      slice,
      len: names.len(),
      entry,
      layer,
      path,
      color_tag: None,
      view: view(image, table, entry, names.len())?,
      direct: direct(ix, table, slice, names.len())?,
   };
   let tints = tints(image, table, &table_layout)
      .ok_or_else(|| "an icon table entry does not read".to_owned())?;
   Ok(IconTable {
      color_tag: color_tag(&tints),
      ..table_layout
   })
}

/// Where code has `table` itself, outside the search for a name, which stops at
/// `len` on its own.
fn direct(ix: &Index<'_>, table: usize, slice: usize, len: usize) -> Found<Direct> {
   let searches = |site: usize| {
      ix.function(site).is_some_and(|func| {
         func
            .steps()
            .iter()
            .any(|step| matches!(step.op, Op::Imm { value, .. } if value == len as u64))
      })
   };
   let mut found = sites(ix, table)
      .into_iter()
      .filter(|&site| !searches(site))
      .collect::<Vec<_>>();
   found.sort_unstable();
   let site = one("icon paths by number", &found)?;
   if matches!(ix.isa, Isa::X86_64 { .. }) {
      through_slice_x86(ix.image, site, slice)
   } else {
      through_slice_arm64(ix.image, site, slice)
   }
   .ok_or_else(|| format!("{site:#x} loads the icon table another way"))
}

/// Where code has `address`, functions too small for an entry of their own
/// included.
fn sites(ix: &Index<'_>, address: usize) -> Vec<usize> {
   if matches!(ix.isa, Isa::X86_64 { .. }) {
      ix.image
         .segments
         .iter()
         .filter(|segment| segment.executable)
         .flat_map(|segment| leas(&segment.bytes, segment.addr, address))
         .collect()
   } else {
      code_refs(ix.image, std::slice::from_ref(&(address..address + 8)))
         .into_iter()
         .map(|(site, _)| site)
         .collect()
   }
}

/// Bytes of `lea reg, [rip + d]`.
const LEA: usize = 7;

/// Every `lea reg, [rip + d]` in `code`, which sits at `addr`, of `target`.
fn leas(code: &[u8], addr: usize, target: usize) -> Vec<usize> {
   memchr::memchr_iter(0x8D, code)
      .filter_map(|opcode| {
         let at = opcode.checked_sub(1)?;
         let &[rex, _, modrm, a, b, c, d] = code.get(at..at + LEA)? else {
            return None;
         };
         let next = addr + at + LEA;
         let to = next.wrapping_add_signed(i32::from_le_bytes([a, b, c, d]) as isize);
         (rex & 0xFB == 0x48 && modrm & 0xC7 == 0x05 && to == target).then_some(addr + at)
      })
      .collect()
}

/// The `lea` at `site` as the `mov` of what `slice` holds.
fn through_slice_x86(image: &Image<'_>, site: usize, slice: usize) -> Option<Direct> {
   let mut code = image.read(site, LEA)?.to_vec();
   let to = i32::try_from(slice.cast_signed() - (site + LEA).cast_signed()).ok()?;
   code[1] = 0x8B;
   code[3..].copy_from_slice(&to.to_le_bytes());
   Some(Direct { at: site, code })
}

/// The `adrp`, `add` pair that ends at `site` as the `adrp`, `ldr` of what
/// `slice` holds.
fn through_slice_arm64(image: &Image<'_>, site: usize, slice: usize) -> Option<Direct> {
   let at = site.checked_sub(4)?;
   let Insn::Adrp { rd: page, .. } = decode(image.read_u32(at)?, at) else {
      return None;
   };
   let Insn::AddImm { rd, rn, .. } = decode(image.read_u32(site)?, site) else {
      return None;
   };
   if rd != page || rn != page || !slice.is_multiple_of(8) {
      return None;
   }
   let pages = (slice >> 12).cast_signed() - (at >> 12).cast_signed();
   if !(-(1 << 20)..1 << 20).contains(&pages) {
      return None;
   }
   let pages = u32::try_from(pages & 0x1F_FFFF).ok()?;
   let reg = u32::from(rd);
   let adrp = 0x9000_0000 | (pages & 3) << 29 | (pages >> 2) << 5 | reg;
   let ldr = 0xF940_0000 | u32::try_from((slice & 0xFFF) / 8).ok()? << 10 | reg << 5 | reg;
   Some(Direct {
      at,
      code: [adrp.to_le_bytes(), ldr.to_le_bytes()].concat(),
   })
}

/// The one place where every entry holds [`VIEW`] twice.
fn view(image: &Image<'_>, table: usize, entry: usize, len: usize) -> Found<usize> {
   let is = |at: usize| image.read_u32(at) == Some(VIEW.to_bits());
   let found = (LAYERS + 0x20..entry - 4)
      .step_by(4)
      .filter(|at| {
         (0..len).all(|id| {
            let at = table + id * entry + at;
            is(at) && is(at + 4)
         })
      })
      .collect::<Vec<_>>();
   crate::one("icon sizes", &found)
}

/// Every layer's tint, as its tag and the word after it, once each entry reads
/// as an icon.
fn tints(image: &Image<'_>, table: usize, at: &IconTable) -> Option<Vec<(u32, u32)>> {
   let mut tints = Vec::new();
   for id in 0..at.len {
      let entry = table + id * at.entry;
      let layers = image.read_usize(entry + LAYERS)?;
      for index in 0..image
         .read_usize(entry + LAYERS + 8)
         .filter(|count| (1..=8).contains(count))?
      {
         let layer = layers.checked_add(index * at.layer)?;
         text(image, layer.checked_add(at.path)?).filter(|path| path.starts_with("icons/"))?;
         tints.push((image.read_u32(layer)?, image.read_u32(layer.checked_add(4)?)?));
      }
   }
   Some(tints)
}

/// The one tag whose next word is an opaque color in every layer that has it.
/// The others carry a string, whose tag has no word next to it.
fn color_tag(tints: &[(u32, u32)]) -> Option<u32> {
   let mut tags = tints
      .iter()
      .filter(|(_, next)| *next != 0)
      .map(|(tag, _)| *tag)
      .collect::<Vec<_>>();
   tags.sort_unstable();
   tags.dedup();
   let &[tag] = tags.as_slice() else {
      return None;
   };
   (tag != 0
      && tints
         .iter()
         .filter(|(have, _)| *have == tag)
         .all(|(_, color)| color & 0xFF == 0xFF))
   .then_some(tag)
}

/// What prints an icon by name, as the menus do with every row's: `None` in a
/// build that has no names to print.
///
/// `derive(Debug)` keeps an enum's names in one text and looks up where a
/// number's starts, checking nothing, then has one function, the same for
/// every enum, print the word there:
///
/// ```text
/// fn(&mut Formatter, names: *const u8, len: usize, start: usize) -> bool
/// ```
///
/// A start past the text's end panics, and a number past the last icon reads
/// its start from whatever follows the list.
pub fn name_printer(ix: &Index<'_>, names: &[String]) -> Found<Option<usize>> {
   /// Names enough to tell the icons' text from another.
   const HEAD: usize = 4;
   /// Instructions from the text's address to the call.
   const NEAR: usize = 8;
   let text = |from: usize| {
      names
         .get(from..from + HEAD)
         .map(|names| format!("{} ", names.join(" ")))
         .ok_or("too few icon names")
   };
   let texts = ix
      .image
      .find_bytes_iter(text(0)?.as_bytes())
      .collect::<Vec<_>>();
   if texts.is_empty() {
      return if ix
         .image
         .find_bytes_iter(text(names.len() / 2)?.as_bytes())
         .next()
         .is_none()
      {
         Ok(None)
      } else {
         Err("the icon names start with another".to_owned())
      };
   }
   let mut printers = texts
      .into_iter()
      .flat_map(|text| sites(ix, text))
      .filter_map(|site| {
         decode_head(ix.image, ix.isa, site, site + NEAR * 16, NEAR)
            .into_iter()
            .find_map(|step| {
               match step.op {
                  Op::Call(target) | Op::Jump(target) => Some(target),
                  _ => None,
               }
            })
      })
      .collect::<Vec<_>>();
   printers.sort_unstable();
   printers.dedup();
   let printer = one("what prints an icon's name", &printers)?;
   hookable(ix, printer)?;
   Ok(Some(printer))
}

/// The table as the locator report prints it.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let names = icon_names(ix.image)?;
   icon_table(ix, &names).map(|table| format!("{table:x?}"))
}

/// [`name_printer`] as the locator report prints it.
pub fn probe_names(ix: &Index<'_>) -> Found<String> {
   let names = icon_names(ix.image)?;
   name_printer(ix, &names)
      .map(|at| at.map_or_else(|| "no names".to_owned(), |at| format!("{at:#x}")))
}

#[cfg(test)]
mod tests {
   use phoenix_hook::{
      arm64::{
         Insn,
         decode,
      },
      image::Format,
   };

   use super::{
      Direct,
      IconTable,
      LAYERS,
      color_tag,
      leas,
      through_slice_arm64,
      through_slice_x86,
      tints,
   };
   use crate::index::test_image::{
      BASE,
      image,
   };

   #[test]
   fn a_lea_of_the_table_is_told_from_others() {
      // mov ecx, ..; lea rcx, [rip + 0x10]; lea r9, [rip + 0x9]; mov rcx, [rip]
      let code = [
         0x90, 0x48, 0x8D, 0x0D, 0x10, 0, 0, 0, 0x4C, 0x8D, 0x0D, 0x09, 0, 0, 0, 0x48, 0x8B, 0x0D,
         0, 0, 0, 0,
      ];
      assert_eq!(leas(&code, 0x1000, 0x1018), [0x1001, 0x1008]);
      assert_eq!(leas(&code, 0x1000, 0x1019), Vec::<usize>::new());
   }

   #[test]
   fn the_list_is_read_out_of_the_slice_instead() {
      // lea r9, [rip + 0]
      let image = image(Format::Pe, vec![0x4C, 0x8D, 0x0D, 0, 0, 0, 0]);
      let direct = through_slice_x86(&image, BASE, BASE + 0x107).expect("a lea");
      assert_eq!(
         (direct.at, direct.code),
         (BASE, vec![0x4C, 0x8B, 0x0D, 0, 1, 0, 0])
      );
   }

   #[test]
   fn an_arm64_pair_becomes_an_adrp_and_a_load() {
      // adrp x10, #0; add x10, x10, #0x30
      let words = [0x9000_000A_u32, 0x9100_C14A];
      let image = image(
         Format::MachO,
         words.iter().flat_map(|word| word.to_le_bytes()).collect(),
      );
      let slice = 0x7F18;
      let direct = through_slice_arm64(&image, BASE + 4, slice).expect("a pair");
      assert_eq!(direct.at, BASE);
      let word = |at: usize| u32::from_le_bytes(direct.code[at..at + 4].try_into().unwrap());
      assert!(matches!(decode(word(0), BASE), Insn::Adrp {
         rd:   10,
         page: 0x7000,
      }));
      assert!(matches!(decode(word(4), BASE + 4), Insn::Load {
         rt: 10,
         rn: 10,
         offset: 0xF18,
         ..
      }));
      assert!(through_slice_arm64(&image, BASE + 4, slice + 4).is_none());
   }

   #[test]
   fn layers_past_the_last_address_are_no_icon() {
      let table = IconTable {
         slice:     0,
         len:       1,
         entry:     0x50,
         layer:     0x30,
         path:      0x18,
         color_tag: None,
         view:      0x40,
         direct:    Direct::default(),
      };
      for layers in [usize::MAX, usize::MAX - 0x18, usize::MAX - 0x20] {
         let mut entry = vec![0; 0x50];
         entry[LAYERS..LAYERS + 8].copy_from_slice(&layers.to_le_bytes());
         entry[LAYERS + 8] = 1;
         assert_eq!(tints(&image(Format::Pe, entry), BASE, &table), None);
      }
   }

   #[test]
   fn a_tint_with_an_opaque_word_is_the_color() {
      assert_eq!(
         color_tag(&[(0, 0), (1, 0), (3, 0xFF), (3, 0xFFFF_FFFF), (2, 0)]),
         Some(3)
      );
      assert_eq!(color_tag(&[(0, 0), (1, 0)]), None);
      assert_eq!(color_tag(&[(3, 0xFF), (3, 0x1234_5600)]), None);
      assert_eq!(color_tag(&[(3, 0xFF), (4, 0xFF)]), None);
   }
}
