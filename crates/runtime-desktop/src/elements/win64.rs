//! A hook's way in and out on Win64, which gives each argument the next place,
//! whatever its kind: the first four in `rcx`, `rdx`, `r8` and `r9` or in
//! `xmm0` to `xmm3`, the rest on the stack above 32 bytes of home space. A
//! detour that is one Rust function cannot take both kinds in a place, so
//! [`enter`] reads every place into a [`Call`] and [`forward`] puts them back,
//! each with unwind info, since Discord's Rust unwinds through them.
//!
//! [`Call::x`] holds the first twelve places, the first four from the
//! integer registers, and [`Call::d`] the four float registers.

use super::Call;

unsafe extern "C-unwind" {
   /// Entered by a hook's detour with its `fn(&Call) -> usize` in `rax`.
   #[link_name = "sunbird_elements_enter"]
   pub fn enter();
   #[link_name = "sunbird_elements_forward"]
   fn sunbird_elements_forward(target: unsafe extern "C" fn(), call: &Call) -> usize;
}

/// Calls `target` with the places of `call`.
///
/// # Safety
/// `target` takes what `call` holds, in at most twelve places.
pub unsafe fn forward(target: unsafe extern "C" fn(), call: &Call) -> usize {
   // SAFETY: forwarded from the caller.
   unsafe { sunbird_elements_forward(target, call) }
}

const _: () = {
   assert!(std::mem::offset_of!(Call, d) == 0x60);
   assert!(std::mem::size_of::<Call>() == 0x80);
};

// `Call` is `#[repr(C)]`: `x` at 0, `d` at 0x60. A caller's place `n` is at
// `rsp + 8 + 8 * n` on entry, under the return address.
std::arch::global_asm!(
   ".text",
   ".globl sunbird_elements_enter",
   ".def sunbird_elements_enter; .scl 2; .type 32; .endef",
   ".p2align 4",
   ".seh_proc sunbird_elements_enter",
   "sunbird_elements_enter:",
   // Home space, then the `Call`, keeping `rsp` 16-byte aligned for the call.
   "sub rsp, 0xA8",
   ".seh_stackalloc 0xA8",
   ".seh_endprologue",
   "mov [rsp + 0x20], rcx",
   "mov [rsp + 0x28], rdx",
   "mov [rsp + 0x30], r8",
   "mov [rsp + 0x38], r9",
   "mov rcx, [rsp + 0xD0]",
   "mov [rsp + 0x40], rcx",
   "mov rcx, [rsp + 0xD8]",
   "mov [rsp + 0x48], rcx",
   "mov rcx, [rsp + 0xE0]",
   "mov [rsp + 0x50], rcx",
   "mov rcx, [rsp + 0xE8]",
   "mov [rsp + 0x58], rcx",
   "mov rcx, [rsp + 0xF0]",
   "mov [rsp + 0x60], rcx",
   "mov rcx, [rsp + 0xF8]",
   "mov [rsp + 0x68], rcx",
   "mov rcx, [rsp + 0x100]",
   "mov [rsp + 0x70], rcx",
   "mov rcx, [rsp + 0x108]",
   "mov [rsp + 0x78], rcx",
   "movsd qword ptr [rsp + 0x80], xmm0",
   "movsd qword ptr [rsp + 0x88], xmm1",
   "movsd qword ptr [rsp + 0x90], xmm2",
   "movsd qword ptr [rsp + 0x98], xmm3",
   "lea rcx, [rsp + 0x20]",
   "call rax",
   "add rsp, 0xA8",
   "ret",
   ".seh_endproc",
   "",
   ".globl sunbird_elements_forward",
   ".def sunbird_elements_forward; .scl 2; .type 32; .endef",
   ".p2align 4",
   ".seh_proc sunbird_elements_forward",
   "sunbird_elements_forward:",
   // Home space and places four to eleven, aligned for the call.
   "sub rsp, 0x68",
   ".seh_stackalloc 0x68",
   ".seh_endprologue",
   "mov rax, rcx",
   "mov rcx, [rdx + 0x20]",
   "mov [rsp + 0x20], rcx",
   "mov rcx, [rdx + 0x28]",
   "mov [rsp + 0x28], rcx",
   "mov rcx, [rdx + 0x30]",
   "mov [rsp + 0x30], rcx",
   "mov rcx, [rdx + 0x38]",
   "mov [rsp + 0x38], rcx",
   "mov rcx, [rdx + 0x40]",
   "mov [rsp + 0x40], rcx",
   "mov rcx, [rdx + 0x48]",
   "mov [rsp + 0x48], rcx",
   "mov rcx, [rdx + 0x50]",
   "mov [rsp + 0x50], rcx",
   "mov rcx, [rdx + 0x58]",
   "mov [rsp + 0x58], rcx",
   "movsd xmm0, qword ptr [rdx + 0x60]",
   "movsd xmm1, qword ptr [rdx + 0x68]",
   "movsd xmm2, qword ptr [rdx + 0x70]",
   "movsd xmm3, qword ptr [rdx + 0x78]",
   "mov rcx, [rdx]",
   "mov r8, [rdx + 0x10]",
   "mov r9, [rdx + 0x18]",
   "mov rdx, [rdx + 0x08]",
   "call rax",
   "add rsp, 0x68",
   "ret",
   ".seh_endproc",
);

#[test]
fn a_hook_passes_on_every_place_and_register() {
   const CALL: Call = Call {
      x: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
      d: [0.5, 1.5, 2.5, 3.5],
   };
   unsafe fn receive(call: Call) -> usize {
      assert_eq!(call, CALL);
      call.x[8]
   }
   let receiver = hook!("test", receive);
   // SAFETY: the receiver only reads the places it is handed.
   assert_eq!(unsafe { forward(receiver.detour, &CALL) }, CALL.x[8]);
}
