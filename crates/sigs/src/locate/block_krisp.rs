//! What the `block-krisp` tweak hooks.
//!
//! The app asks its media engine whether noise cancellation is supported
//! through one method, which its voice settings leave the Krisp choice out on.
//! The engine sits in the media library, which the app loads on first use or
//! has linked in (Linux on arm64), and starts Krisp with `krispGlobalInit`.
//! For calls the app starts the engine in a process of its own, `discord_media`,
//! and hands it the engine's options, serialized. A `krisp_model_dir` among
//! them is taken as it is, in place of looking for the models, so Krisp cannot
//! start on a folder that is not there. Where Krisp fails, the app shows a
//! notice.

use std::slice;

use phoenix_hook::{
   arm64,
   image::Image,
};

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Step,
   },
   locate::serde_layout,
   one,
   only,
};

/// The engine option naming the folder of Krisp's models.
pub const MODEL_DIR: &[u8] = b"krisp_model_dir";

/// Logged by `krispGlobalInit` when it is given no folder.
const GLOBAL_INIT: &[u8] = b"krispGlobalInit: Null input argument";
/// The largest `krispGlobalInit` taken.
const MOST_INIT: usize = 0x800;
/// How many calls before the options' own the selected option is worked out.
const REACH: usize = 6;
/// The fewest calls the function working it out makes.
const MODE_CALLS: usize = 5;
/// The largest it is.
const MOST_MODE: usize = 0x180;
/// The fewest places that ask whether noise cancellation is supported.
const ASKERS: usize = 6;
/// How many steps in the library's loader takes its closure.
const TAKE_STEPS: usize = 24;
/// How far after an option's name the call serializing it is.
const OPTION_STEPS: usize = 12;

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct BlockKrisp {
   /// `fn(&MediaEngine) -> bool`.
   pub supported:   usize,
   /// What shows the notice that Krisp is unavailable. It takes two words,
   /// the failure or its kind and `&mut App`, owns neither and returns nothing.
   pub notice:      usize,
   /// `fn(out, options, name: &str, value: &Option<PathBuf>) -> out`, which
   /// serializes the engine's options that are paths, [`MODEL_DIR`] among them.
   pub path_option: usize,
   pub init:        Init,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub enum Init {
   /// `krispGlobalInit` itself, `fn(folder, log, level) -> c_int`.
   Linked(usize),
   /// What loads the media library, `fn(&mut Option<impl FnOnce()>,
   /// &OnceState)`, the last left out where nothing reads it. The library is
   /// mapped and nothing in it but its version was asked once this returns.
   Library(usize),
}

pub fn block_krisp(ix: &Index<'_>) -> Found<BlockKrisp> {
   Ok(BlockKrisp {
      supported:   supported(ix)?,
      notice:      notice(ix)?,
      path_option: path_option(ix)?,
      init:        init(ix)?,
   })
}

/// The one caller of what holds the notice's text.
fn notice(ix: &Index<'_>) -> Found<usize> {
   let text = ix
      .literal(b"DESKTOP_KRISP_UNAVAILABLE_NOTICE")
      .one("Krisp notice text")?;
   let callers = callers(ix, text.start);
   one("Krisp notice", &callers).map(|func| func.start)
}

/// The function serializing `krisp_model_dir`, which serializes the engine's
/// `krisp_sdk_lib` too.
fn path_option(ix: &Index<'_>) -> Found<usize> {
   let found = ix
      .text(MODEL_DIR)
      .into_iter()
      .flat_map(|hit| ix.flat_loaders(hit..hit + 1).iter().copied().collect::<Vec<_>>())
      .filter_map(|func| {
         let steps = func.flat_steps();
         option_serializer(ix, &steps, MODEL_DIR)
            .filter(|&path| option_serializer(ix, &steps, b"krisp_sdk_lib") == Some(path))
      })
      .collect();
   only(found, "media engine path option")
}

/// What `steps` call with option `name`. The result comes back through a
/// slot, which x86 passes before the other arguments.
fn option_serializer(ix: &Index<'_>, steps: &[Step], name: &[u8]) -> Option<usize> {
   if ix.isa == Isa::Aarch64 {
      return serde_layout::field_serializer(ix, steps, name).ok();
   }
   let key = ix.isa.slot_arg(1)?;
   let named = steps.iter().position(|step| {
      matches!(step.op, Op::Addr { reg, target } if reg == key
         && ix.image.read(target, name.len()) == Some(name))
   })?;
   steps[named + 1..]
      .iter()
      .take(OPTION_STEPS)
      .take_while(|step| !matches!(step.op, Op::Addr { reg, .. } if reg == key))
      .find_map(|step| {
         match step.op {
            Op::Call(target) => Some(target),
            _ => None,
         }
      })
}

/// The noise suppression options are built right after the selected one is
/// worked out, by a function whose first call asks whether noise cancellation
/// is supported.
fn supported(ix: &Index<'_>) -> Found<usize> {
   let options = ix
      .literal(b"USER_SETTINGS_NOISE_CANCELLATION_DISABLED")
      .one("noise suppression options")?;
   let mut found = Vec::new();
   for page in callers(ix, options.start) {
      let calls = page.calls();
      for (at, _) in calls
         .iter()
         .enumerate()
         .filter(|&(_, &callee)| callee == options.start)
      {
         let mode = calls[at.saturating_sub(REACH)..at]
            .iter()
            .rev()
            .filter_map(|&callee| ix.func(callee).ok())
            .filter(|func| func.size() <= MOST_MODE)
            .find_map(|func| {
               let calls = func.calls();
               (calls.len() >= MODE_CALLS).then(|| calls[0])
            });
         found.extend(mode);
      }
   }
   let supported = only(found, "noise cancellation support")?;
   let askers = callers(ix, supported).len();
   if askers < ASKERS {
      return Err(format!("{supported:#x} is asked in {askers} places, not the support check"));
   }
   Ok(supported)
}

fn init(ix: &Index<'_>) -> Found<Init> {
   let linked = ix.literal(GLOBAL_INIT);
   if linked.iter().next().is_some() {
      return linked.one("krispGlobalInit").map(|func| Init::Linked(func.start));
   }
   let opener = ix.literal(b"dme_get_interface");
   // The closure opens the library itself, or calls what does.
   let found = opener
      .iter()
      .flat_map(|func| [vec![*func], callers(ix, func.start)].concat())
      .filter(|func| takes_closure(ix, func))
      .map(|func| func.start)
      .collect::<Vec<_>>();
   only(found, "media library loader").map(Init::Library)
}

/// Whether `func` opens by taking the closure out of the `Option` its argument
/// points at, as `Once` calls it.
fn takes_closure(ix: &Index<'_>, func: &Func<'_>) -> bool {
   let Some(arg) = ix.isa.arg(0) else {
      return false;
   };
   let steps = func.flat_steps();
   let mut option = None;
   steps.iter().take(TAKE_STEPS).any(|step| {
      match step.op {
         Op::Load {
            reg, base, offset: 0, ..
         } if base == arg && option.is_none() => {
            option = Some(reg);
            false
         },
         Op::Load { base, offset: 0, .. } => option == Some(base),
         _ => false,
      }
   })
}

/// The functions calling `func`, also through a pointer to it, as Linux builds
/// call across crates.
fn callers<'ix>(ix: &'ix Index<'_>, func: usize) -> Vec<Func<'ix>> {
   let mut found = ix
      .call_sites(func)
      .into_iter()
      .filter_map(|site| ix.function(site))
      .collect::<Vec<_>>();
   for slot in ix.image.pointers_to(func) {
      found.extend(ix.loaders(slot..slot + 1).iter().copied());
   }
   found.sort_unstable_by_key(|func| func.start);
   found.dedup_by_key(|func| func.start);
   found
}

/// `krispGlobalInit` in the loaded media library `image`, whose code is `isa`.
/// The library is not worth an [`Index`]: this reads it once, for one text.
pub fn library_init(image: &Image<'_>, isa: Isa) -> Found<usize> {
   let text = one("krispGlobalInit's text", &image.find_data(GLOBAL_INIT))?;
   let loads = if isa == Isa::Aarch64 {
      arm64::code_refs(image, slice::from_ref(&(text..text + 1)))
         .into_iter()
         .map(|(site, _)| site)
         .collect::<Vec<_>>()
   } else {
      image
         .rip_refs(text..text + 1)
         .into_iter()
         .map(|(field, _)| field)
         .filter(|&field| field.checked_sub(3).is_some_and(|at| is_lea(image, at)))
         .collect()
   };
   let starts = loads
      .into_iter()
      .filter_map(|site| image.function_bounds(site))
      .filter(|&(start, end)| end - start <= MOST_INIT)
      .map(|(start, _)| start)
      .collect::<Vec<_>>();
   only(starts, "krispGlobalInit")
}

/// Whether `lea r64, [rip + disp32]` is at `at`.
fn is_lea(image: &Image<'_>, at: usize) -> bool {
   matches!(image.read(at, 3), Some(&[0x48 | 0x4C, 0x8D, modrm]) if modrm & 0xC7 == 0x05)
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::index::test_image::{
      BASE,
      macho,
   };

   const X86: Isa = Isa::X86_64 { win64: false };

   /// Two functions, at 0 and 0x20, the second loading the text at 0x80.
   fn library(texts: usize) -> Image<'static> {
      let mut code = vec![0xCC; 0x100];
      // `mov ebx, ecx; lea rdx, [rip + text]`.
      code[0x20..0x22].copy_from_slice(&[0x8B, 0xD9]);
      code[0x22..0x25].copy_from_slice(&[0x48, 0x8D, 0x15]);
      code[0x25..0x29].copy_from_slice(&(0x80_i32 - 0x29).to_le_bytes());
      for text in 0..texts {
         let at = 0x80 + text * 0x40;
         code[at..at + GLOBAL_INIT.len()].copy_from_slice(GLOBAL_INIT);
      }
      macho(code, &[1, 0x20, 0x40, 0])
   }

   #[test]
   fn finds_the_library_start_by_its_text() {
      let mut image = library(1);
      assert!(is_lea(&image, BASE + 0x22));
      assert!(!is_lea(&image, BASE + 0x20));
      // A Mach-O's text sits outside its code sections.
      image.format = phoenix_hook::image::Format::Elf;
      assert_eq!(library_init(&image, X86), Ok(BASE + 0x20));
   }

   #[test]
   fn takes_no_library_without_one_match() {
      for texts in [0, 2] {
         let mut image = library(texts);
         image.format = phoenix_hook::image::Format::Elf;
         assert!(library_init(&image, X86).is_err());
      }
   }
}
