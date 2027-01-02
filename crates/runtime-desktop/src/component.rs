//! Our own elements inside a Discord leyline node: a keyed component node
//! whose closure draws a GPUI element, the kind the video poster's star and
//! the hover bar's buttons are drawn through.

use std::ffi::c_void;

use phoenix_sigs::locate::favorite_media::{
   POSTER_ELEMENT_CAP,
   PosterComponent,
   PosterStar,
};

use crate::gpui::{
   self,
   RawAnyElement,
   RawDiv,
   RcFnVtbl,
};

type NodeFn = unsafe extern "C" fn() -> usize;
type StrFn = unsafe extern "C" fn(
   *mut u8,
   *const u8,
   usize,
   *mut gpui::RcInner,
   *const RcFnVtbl,
   usize,
) -> *mut u8;
type PushFn = unsafe extern "C" fn(usize, *mut u8) -> usize;

/// `Fn::call(&self, (&mut Window, &mut App)) -> AnyElement` for a component
/// whose closure holds one `u64`.
pub type DrawFn =
   unsafe extern "C" fn(*mut RawAnyElement, *const u64, usize, usize) -> *mut RawAnyElement;

/// The vtable of the closure behind [`Components::push`].
pub const fn vtable(draw: DrawFn) -> RcFnVtbl {
   RcFnVtbl::for_u64(draw as *const c_void)
}

/// Fills `out` with what `build` makes of the closure's number, or nothing.
///
/// # Safety
///
/// The arguments are those GPUI calls the closure behind
/// [`Components::push`] with.
pub unsafe fn draw(
   out: *mut RawAnyElement,
   slot: *const u64,
   app: usize,
   build: impl Fn(u64) -> Option<RawDiv> + std::panic::RefUnwindSafe,
) -> *mut RawAnyElement {
   let element = std::panic::catch_unwind(|| {
      // SAFETY: the closure holds the number [`Components::push`] gave it.
      let payload = unsafe { slot.read() };
      gpui::with_app(app as *mut c_void, || build(payload)).and_then(gpui::div_any)
   })
   .ok()
   .flatten();
   if let Some(element) = element.or_else(|| gpui::div_any(gpui::raw_div()?)) {
      // SAFETY: `out` is the closure's uninitialised return slot.
      unsafe { out.write(element) };
   }
   out
}

/// Discord's calls for making a keyed component and adding it to a node.
#[derive(Clone, Copy)]
pub struct Components {
   node_new:  NodeFn,
   component: PosterComponent,
   push:      PushFn,
}

impl Components {
   /// This build's calls, or why there are none.
   pub fn locate(ix: &crate::located::LazyIndex<'_>) -> Result<Self, String> {
      let poster = crate::located::FAVORITE_MEDIA
         .get(ix)
         .map(|found| found.poster)?
         .ok_or("no component node on this build")?;
      Self::new(&poster)
   }

   fn new(poster: &PosterStar) -> Result<Self, String> {
      if poster.element_size == 0 || poster.element_size > POSTER_ELEMENT_CAP {
         return Err(format!(
            "a component is {:#x} bytes, past {POSTER_ELEMENT_CAP:#x}",
            poster.element_size
         ));
      }
      // SAFETY: the favorite media locator checked both against the video
      // poster's own calls: `() -> node` and `(node, &component) -> node`.
      Ok(unsafe {
         Self {
            node_new:  std::mem::transmute::<usize, NodeFn>(poster.node_new),
            component: poster.component,
            push:      std::mem::transmute::<usize, PushFn>(poster.push),
         }
      })
   }

   /// A new node with nothing in it. Call it on the render thread.
   #[cfg(all(windows, x86_desktop))]
   pub fn node(&self) -> usize {
      // SAFETY: the locator checked that the constructor takes nothing.
      unsafe { (self.node_new)() }
   }

   /// `node` with a component keyed `key` added last, drawn by `vtbl`'s
   /// closure holding `payload`. `node` comes back as it was when there is no
   /// memory for it.
   ///
   /// # Safety
   ///
   /// `node` is a live node owned by the caller, on the render thread, which
   /// uses the returned node in its place.
   pub unsafe fn push(
      &self,
      node: usize,
      key: &str,
      payload: u64,
      vtbl: &'static RcFnVtbl,
   ) -> usize {
      let Some(rc) = gpui::alloc_rc_u64(payload) else {
         return node;
      };
      let vtbl = std::ptr::from_ref(vtbl);
      let mut element = gpui::Scratch::<POSTER_ELEMENT_CAP>::zeroed();
      // SAFETY: the locator checked these; the component takes the Rc and the
      // fallback node, and the push moves the component, which fits
      // `element`, into `node`.
      unsafe {
         let fallback = (self.node_new)();
         let mut boxed = gpui::Scratch::<POSTER_ELEMENT_CAP>::zeroed();
         let fallback = if let Some(tag) = self.component.box_tag {
            let Some(boxed_node) = gpui::alloc_box_usize(fallback) else {
               return node;
            };
            boxed
               .as_mut_ptr()
               .cast::<[u64; 2]>()
               .write_unaligned([tag, boxed_node as u64]);
            boxed.as_mut_ptr() as usize
         } else {
            fallback
         };
         std::mem::transmute::<usize, StrFn>(self.component.build)(
            element.as_mut_ptr(),
            key.as_ptr(),
            key.len(),
            rc,
            vtbl,
            fallback,
         );
         (self.push)(node, element.as_mut_ptr())
      }
   }
}
