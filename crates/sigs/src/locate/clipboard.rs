//! GPUI's Windows `read_from_clipboard`.
//!
//! Every paste in the client reads the clipboard through it:
//! `App::read_from_clipboard` calls it through the
//! platform's vtable, and Discord's own paste helpers call that.
//!
//! The method is `fn(out: *mut Option<ClipboardItem>, &self)`. It opens the
//! clipboard (retrying), counts and walks its formats with
//! `CountClipboardFormats` / `EnumClipboardFormats` / `GetClipboardData`, and
//! panics at a `Location` in the vendored GPUI's `src/clipboard.rs`. Both of
//! its `None` paths, the clipboard failing to open and no entry read, write
//! only the first word of `out`, as `u64::MAX`:
//!
//! ```text
//! mov  rsi, rcx                 ; out
//! xor  ecx, ecx
//! call open_clipboard_retrying
//! test al, al
//! je   none                     ; mov qword ptr [rsi], -1
//! ...
//! mov  rsi, [rbp-38h]
//! mov  qword ptr [rsi], -1      ; no entries
//! ```
//!
//! It is found among the functions panicking in a `src/clipboard.rs` as the
//! one a vtable points at, itself or through a jump, that stores `-1` through its first argument on at
//! least two paths.

use phoenix_hook::image::Format;

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
      Value,
   },
};

/// The source file GPUI's Windows clipboard lives in, either separator.
const SOURCE: &str = "src/clipboard.rs";

/// What `None` writes to the first word of `out`.
const NONE: u64 = u64::MAX;

/// The steps from the entry within which the first argument is copied to the
/// register the `None` stores go through.
const HEAD: usize = 24;

/// `GPUI`'s Windows `read_from_clipboard`, `fn(out, &self) -> out`, which
/// writes `u64::MAX` to `out[0]` for `None`.
pub fn clipboard_read(ix: &Index<'_>) -> Found<usize> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) || ix.image.format != Format::Pe {
      return Err("the clipboard read is only located on Windows x86-64".to_owned());
   }
   let out = ix.isa.arg(0).ok_or("ISA has no first argument register")?;
   let found = ix.source(SOURCE).filter(|func| {
      // 101989's vtable points at a jump to it.
      let listed = |at: usize| !ix.image.pointers_to(at).is_empty();
      if !listed(func.start) && !ix.call_sites(func.start).into_iter().any(listed) {
         return false;
      }
      let steps = func.steps();
      // The register the entry parks `out` in, `mov rsi, rcx`.
      let parked = steps.iter().take(HEAD).find_map(|step| {
         match step.op {
            Op::Move { dst, src } if src == out => Some(dst),
            _ => None,
         }
      });
      let Some(parked) = parked else {
         return false;
      };
      let nones = steps
         .iter()
         .filter(|step| {
            matches!(
               step.op,
               Op::Store {
                  value: Value::Imm(NONE),
                  base,
                  offset: 0,
                  size: 8,
               } if base == parked
            )
         })
         .count();
      nones >= 2
   });
   found.one("the GPUI clipboard read").map(|func| func.start)
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) || ix.image.format != Format::Pe {
      return Ok("unsupported desktop target".to_owned());
   }
   let func = clipboard_read(ix)?;
   crate::locate::hookable(ix, func)
}
