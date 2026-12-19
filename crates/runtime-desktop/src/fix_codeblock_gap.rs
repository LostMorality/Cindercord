//! A code block followed by more text sits right on top of that text. For the
//! `fix-codeblock-gap` tweak ([`phoenix_sigs::locate::fix_codeblock_gap`]).
//!
//! Redirects the markdown parser's one call to its code block rule, so that
//! while held a block that parsed also eats one newline right after its
//! closing fence, as Equicord's tweak makes the web rule's match end in `\n?`.
//! That newline would otherwise become a line break, an empty line, under the
//! block.

use std::sync::{
   Mutex,
   OnceLock,
   PoisonError,
   atomic::{
      AtomicBool,
      Ordering,
   },
};

use phoenix_sigs::locate::fix_codeblock_gap;

/// The parser's input: the rest of the message as a `&str`, then fields only
/// the input's advance moves.
#[repr(C)]
struct Input {
   ptr: *const u8,
   len: usize,
}

/// `fn(out: &mut Option<CodeBlock>, input: &mut Input) -> &mut Option<CodeBlock>`.
/// `out`'s first word is `u64::MAX` when no block parsed.
type RuleFn = unsafe extern "C" fn(*mut u64, *mut Input) -> *mut u64;
/// `fn(input: &mut Input, n: usize) -> &str`, of which only the pointer half,
/// in the return register, is read.
type AdvanceFn = unsafe extern "C" fn(*mut Input, usize) -> *const u8;

/// The rule's `out` when no block parsed.
const NO_BLOCK: u64 = u64::MAX;

static RULE: OnceLock<RuleFn> = OnceLock::new();
static ADVANCE: OnceLock<AdvanceFn> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);
/// Plugins holding the tweak.
static HOLDERS: Mutex<usize> = Mutex::new(0);

/// Hooks this build's code block rule call, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   let rule = match crate::located::get("fix_codeblock_gap::code_block_rule", || {
      fix_codeblock_gap::code_block_rule(ix)
   }) {
      Ok(rule) => rule,
      Err(err) => {
         log::warn!("code block gap: {err}");
         return;
      },
   };
   let image = match phoenix_runtime::target() {
      Ok(image) => image,
      Err(err) => {
         log::warn!("code block gap: {err}");
         return;
      },
   };
   // SAFETY: the locator checked `advance` is the function both fence
   // combinators end in, called with the input and a byte count.
   let advance = unsafe { std::mem::transmute::<usize, AdvanceFn>(rule.advance) };
   let _ = ADVANCE.set(advance);
   let detour = rule_detour as *const () as usize;
   // SAFETY: runs before Discord's threads; `detour` has the rule's ABI.
   let Some(original) =
      (unsafe { crate::hook_call::<RuleFn>(&image, rule.site, detour, "code block gap") })
   else {
      return;
   };
   let _ = RULE.set(original);
   READY.store(true, Ordering::Release);
   log::info!("code block gap: hooked the code block rule @ {:#x}", rule.site);
}

/// Takes a hold. False when this build's rule was not hooked.
pub fn acquire() -> bool {
   if !READY.load(Ordering::Acquire) {
      return false;
   }
   let mut holders = HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
   *holders += 1;
   ON.store(true, Ordering::Release);
   // Held through the store, so a release cannot turn it off in between.
   drop(holders);
   true
}

/// Drops a hold [`acquire`] took, keeping the gap again after the last.
pub fn release() {
   let mut holders = HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
   if *holders == 0 {
      return;
   }
   *holders -= 1;
   if *holders == 0 {
      ON.store(false, Ordering::Release);
   }
   drop(holders);
}

unsafe extern "C" fn rule_detour(out: *mut u64, input: *mut Input) -> *mut u64 {
   let rule = *RULE.wait();
   // SAFETY: forwards to Discord's rule with its arguments.
   let result = unsafe { rule(out, input) };
   if !ON.load(Ordering::Acquire) || out.is_null() || input.is_null() {
      return result;
   }
   // SAFETY: `out` is the rule's result slot it just wrote, and `input` the
   // parser's input it just moved past the closing fence.
   let (parsed, newline) = unsafe {
      let input = &*input;
      (*out != NO_BLOCK, input.len > 0 && !input.ptr.is_null() && *input.ptr == b'\n')
   };
   if parsed
      && newline
      && let Some(advance) = ADVANCE.get()
   {
      // SAFETY: Discord's own advance over one ASCII byte, a char boundary.
      unsafe { advance(input, 1) };
   }
   result
}
