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
type KeyFn = unsafe extern "C" fn(*mut u8, *const u8, usize) -> *mut u8;
type IdFn =
   unsafe extern "C" fn(*mut u8, *const u8, *mut gpui::RcInner, *const RcFnVtbl, usize) -> *mut u8;
type PushFn = unsafe extern "C" fn(usize, *mut u8) -> usize;

/// `Fn::call(&self, (&mut Window, &mut App)) -> AnyElement` for a component
/// whose closure holds one `u64`.
pub type DrawFn =
   unsafe extern "C" fn(*mut RawAnyElement, *const u64, usize, usize) -> *mut RawAnyElement;

/// The vtable of the closure behind [`Components::push`].
pub const fn vtable(draw: DrawFn) -> RcFnVtbl {
   RcFnVtbl::for_u64(draw as *const c_void)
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
         match self.component {
            PosterComponent::Str(component) => {
               std::mem::transmute::<usize, StrFn>(component)(
                  element.as_mut_ptr(),
                  key.as_ptr(),
                  key.len(),
                  rc,
                  vtbl,
                  fallback,
               );
            },
            PosterComponent::Fallback { component, tag, .. } => {
               let Some(boxed_node) = gpui::alloc_box_usize(fallback) else {
                  return node;
               };
               let mut boxed = gpui::Scratch::<POSTER_ELEMENT_CAP>::zeroed();
               boxed
                  .as_mut_ptr()
                  .cast::<[u64; 2]>()
                  .write_unaligned([tag, boxed_node as u64]);
               std::mem::transmute::<usize, StrFn>(component)(
                  element.as_mut_ptr(),
                  key.as_ptr(),
                  key.len(),
                  rc,
                  vtbl,
                  boxed.as_mut_ptr() as usize,
               );
            },
            PosterComponent::Id {
               key: make_id,
               component,
            } => {
               let mut id = gpui::Scratch::<64>::zeroed();
               std::mem::transmute::<usize, KeyFn>(make_id)(
                  id.as_mut_ptr(),
                  key.as_ptr(),
                  key.len(),
               );
               std::mem::transmute::<usize, IdFn>(component)(
                  element.as_mut_ptr(),
                  id.as_ptr(),
                  rc,
                  vtbl,
                  fallback,
               );
            },
         }
         (self.push)(node, element.as_mut_ptr())
      }
   }
}
