//! Node trees plugins mount over the account row (`ui.mount` of `user-panel`),
//! among the panels of [`super`].
//!
//! The room a tree takes is the height of its root, which the plugin says, and
//! that of the boxes in it that open while the pointer is over it.

use std::{
   ffi::c_void,
   sync::{
      Arc,
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicU32,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::{
   BoxStyle,
   MotionKind,
   PageEvent,
   PageKind,
   PageNode,
};

use crate::{
   gpui::RawDiv,
   headers::chrome_px,
   modal,
};

/// How long a box takes to open or close under the pointer.
const OPENS: Duration = Duration::from_millis(200);

struct Held {
   id:    u64,
   root:  PageNode,
   /// How far its boxes were open when that last changed, and where to since.
   from:  f32,
   open:  bool,
   since: Instant,
}

impl Held {
   /// How far its boxes are open at `now`, from 0 to 1.
   fn share(&self, now: Instant) -> f32 {
      let went = now.saturating_duration_since(self.since).as_secs_f32() / OPENS.as_secs_f32();
      let to = if self.open { 1.0 } else { 0.0 };
      // CSS's `ease` is near enough to this.
      let eased = 1.0 - (1.0 - went.min(1.0)).powi(3);
      (to - self.from).mul_add(eased, self.from)
   }

   /// Starts opening or closing, and returns whether it is under way.
   fn aim(&mut self, open: bool, now: Instant) -> bool {
      if self.open != open {
         self.from = self.share(now);
         self.open = open;
         self.since = now;
      }
      now.saturating_duration_since(self.since) < OPENS
   }
}

static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());
/// How wide the last panel was that the pointer was over, as `f32` bits.
static WIDTH: AtomicU32 = AtomicU32::new(0);

fn held() -> MutexGuard<'static, Vec<Held>> {
   HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn any() -> bool {
   !held().is_empty()
}

pub fn ids() -> Vec<u64> {
   held().iter().map(|panel| panel.id).collect()
}

pub fn holds(id: u64) -> bool {
   held().iter().any(|panel| panel.id == id)
}

/// Draws the account area again.
pub fn redraw() {
   #[cfg(x86_desktop)]
   crate::redraw::invalidate_or_fallback(&[crate::redraw::Target::UserPanel]);
   #[cfg(not(x86_desktop))]
   crate::accessories::invalidate_discord_windows();
}

/// Draws `root` as wasm page `id`, over the panels made after it.
pub fn mount(id: u64, root: PageNode) {
   let mut panels = held();
   let at = panels.partition_point(|panel| panel.id < id);
   panels.insert(at, Held {
      id,
      root,
      from: 0.0,
      open: false,
      since: Instant::now(),
   });
   drop(panels);
   // The room under the server list changes with it, which is another view.
   crate::accessories::invalidate_discord_windows();
}

/// Replaces what page `id` draws, `false` when it is none of these.
pub fn update(id: u64, root: &PageNode) -> bool {
   let mut panels = held();
   let Some(panel) = panels.iter_mut().find(|panel| panel.id == id) else {
      return false;
   };
   let moves = room_changes(&panel.root, root);
   panel.root = root.clone();
   drop(panels);
   crate::plugin_menu::update_from(id, Some(root));
   if moves {
      crate::accessories::invalidate_discord_windows();
   } else {
      redraw();
   }
   true
}

/// Takes page `id` down, `false` when it is none of these.
pub fn unmount(id: u64) -> bool {
   let mut panels = held();
   let before = panels.len();
   panels.retain(|panel| panel.id != id);
   let taken = panels.len() != before;
   drop(panels);
   if taken {
      crate::plugin_menu::update_from(id, None);
      modal::forget_panel_actions(id);
      modal::recycle_page_later(None, &[id]);
      crate::accessories::invalidate_discord_windows();
   }
   taken
}

/// How wide a panel is inside its frame at 100% zoom, once the pointer was
/// over one.
#[cfg(x86_desktop)]
pub fn width() -> Option<f32> {
   let width = f32::from_bits(WIDTH.load(Ordering::Relaxed));
   (width > 0.0).then_some(width)
}

const fn style(node: &PageNode) -> Option<&BoxStyle> {
   match &node.kind {
      PageKind::Box(style) => Some(style),
      _ => None,
   }
}

fn px(length: u32) -> f32 {
   f32::from(u16::try_from(length).unwrap_or(u16::MAX))
}

/// How high `child` of a panel is once the pointer is over that, when it is a
/// box that takes no room until then.
fn opens(child: &PageNode) -> Option<f32> {
   (child.extras.hover_shown && child.extras.layer.is_none())
      .then(|| style(child)?.height.map(px))
      .flatten()
}

/// The room `root` takes with its boxes open by `share`, 0 when it is down.
fn room(root: &PageNode, share: f32) -> f32 {
   let Some(style) = style(root).filter(|style| style.opacity > 0.0) else {
      return 0.0;
   };
   let opened: f32 = root.children.iter().filter_map(opens).sum();
   opened.mul_add(share, style.height.map_or(0.0, px))
}

/// Whether `new` takes other room than `old`, closed or open.
fn room_changes(old: &PageNode, new: &PageNode) -> bool {
   [0.0, 1.0]
      .into_iter()
      .any(|share| room(old, share).to_bits() != room(new, share).to_bits())
}

/// `root` as high as it is with its boxes open by `share`.
fn opened(root: &PageNode, share: f32, open: bool) -> PageNode {
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "a panel's height, which is positive and small"
   )]
   let whole = |length: f32| length.round() as u32;
   let mut root = root.clone();
   let high = room(&root, share);
   if let PageKind::Box(style) = &mut root.kind {
      style.height = Some(whole(high));
   }
   for child in &mut root.children {
      let Some(full) = opens(child) else {
         continue;
      };
      child.extras.hover_shown = false;
      if let PageKind::Box(style) = &mut child.kind {
         style.height = Some(whole(full * share));
         // It only fades in, so that nothing is cut off as it closes.
         style.opacity *= if open { share } else { 0.0 };
      }
   }
   root
}

/// `node` with every length `zoom` times as long.
fn zoomed(node: &mut PageNode, zoom: f32) {
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "a length in a panel, which is positive and small"
   )]
   let to = |length: &mut u32| {
      if *length > 1 {
         *length = (px(*length) * zoom).round() as u32;
      }
   };
   match &mut node.kind {
      PageKind::Box(style) => {
         to(&mut style.gap);
         to(&mut style.radius);
         for pair in [&mut style.padding, &mut style.margin] {
            to(&mut pair.0);
            to(&mut pair.1);
         }
         [
            &mut style.width,
            &mut style.min_width,
            &mut style.max_width,
            &mut style.height,
         ]
         .into_iter()
         .flatten()
         .for_each(to);
         to(&mut style.border_width);
      },
      PageKind::Label(label) => {
         to(&mut label.size);
         if let Some(lines) = &mut label.lines {
            to(&mut lines.width);
         }
      },
      PageKind::Image { width, height, .. }
      | PageKind::PickedImage { width, height, .. }
      | PageKind::Panes { width, height } => {
         to(width);
         to(height);
      },
      PageKind::Avatar { size, .. } | PageKind::ServerIcon { size, .. } => to(size),
      PageKind::Scroll {
         max_height: Some(height),
         ..
      } => to(height),
      _ => {},
   }
   let extras = &mut node.extras;
   if let Some(layer) = &mut extras.layer {
      layer.inset = layer.inset.map(|edge| edge.map(|edge| edge * zoom));
   }
   if let Some(radius) = &mut extras.image_radius {
      *radius *= zoom;
   }
   if let Some(bar) = &mut extras.bar {
      bar.height *= zoom;
      bar.thumb *= zoom;
   }
   for shadow in &mut extras.shadows {
      for length in [
         &mut shadow.x,
         &mut shadow.y,
         &mut shadow.blur,
         &mut shadow.spread,
      ] {
         *length *= zoom;
      }
   }
   if let Some(margin) = &mut extras.scroll_end {
      *margin *= zoom;
   }
   if let Some(reveal) = &mut extras.reveal {
      to(&mut reveal.height);
   }
   if let Some(motion) = &mut extras.motion
      && matches!(motion.kind, MotionKind::ShiftX | MotionKind::ShiftY)
   {
      for (_, shift) in &mut motion.frames {
         *shift *= zoom;
      }
   }
   for child in &mut node.children {
      zoomed(child, zoom);
   }
}

/// A tree this frame draws.
pub(super) struct Shown {
   pub id:     u64,
   root:       PageNode,
   /// The room it takes at 100% zoom, its frame left out.
   pub height: f32,
}

/// The trees that are up, as they are now. Boxes on their way ask for the next
/// frame.
pub(super) fn shown() -> Vec<Shown> {
   let now = Instant::now();
   let mut moving = false;
   let shown: Vec<_> = held()
      .iter_mut()
      .filter_map(|panel| {
         let over = modal::over::bounds(panel.id, panel.root.key);
         if let Some([_, _, width, _]) = over {
            WIDTH.store((width / zoom()).to_bits(), Ordering::Relaxed);
         }
         moving |= panel.root.children.iter().any(|child| opens(child).is_some())
            && panel.aim(over.is_some(), now);
         let share = panel.share(now);
         let height = room(&panel.root, share);
         (height > 0.0).then(|| {
            Shown {
               id: panel.id,
               root: opened(&panel.root, share, panel.open),
               height,
            }
         })
      })
      .collect();
   // SAFETY: the panels are built while the view with the account row renders,
   // in the window that renders now.
   #[cfg(x86_desktop)]
   if !shown.is_empty() {
      unsafe { crate::redraw::capture(crate::redraw::Target::UserPanel, modal::last_window()) };
   }
   if moving {
      tick();
   }
   shown
}

/// The room every tree takes together, `gap` between them, at 100% zoom.
pub(super) fn heights() -> Vec<f32> {
   let now = Instant::now();
   held()
      .iter()
      .map(|panel| room(&panel.root, panel.share(now)))
      .filter(|height| *height > 0.0)
      .collect()
}

/// Draws the account area again until boxes on their way are there.
fn tick() {
   use std::sync::atomic::AtomicBool;

   const FRAME: Duration = Duration::from_millis(16);
   static TICKING: AtomicBool = AtomicBool::new(false);
   if TICKING.swap(true, Ordering::AcqRel) {
      return;
   }
   let spawned = std::thread::Builder::new()
      .name("sunbird-panel-opens".to_owned())
      .spawn(|| {
         loop {
            std::thread::sleep(FRAME);
            let now = Instant::now();
            let moving = held()
               .iter()
               .any(|panel| now.saturating_duration_since(panel.since) < OPENS);
            if !moving {
               // Before the last draw, so a box that starts now gets a thread
               // of its own.
               TICKING.store(false, Ordering::Release);
               crate::accessories::invalidate_discord_windows();
               return;
            }
            redraw();
         }
      });
   if spawned.is_err() {
      TICKING.store(false, Ordering::Release);
      redraw();
   }
}

fn zoom() -> f32 {
   chrome_px(100.0) / 100.0
}

/// The nodes of `shown`, which fill their card.
pub(super) fn draw(shown: &Shown, app: *mut c_void) -> Option<RawDiv> {
   let id = shown.id;
   let mut root = shown.root.clone();
   let zoom = zoom();
   if (zoom - 1.0).abs() > 0.001 {
      zoomed(&mut root, zoom);
   }
   let on_event: Arc<dyn Fn(PageEvent) + Send + Sync> =
      Arc::new(move |event| phoenix_runtime::wasm_page_event(id, event));
   // SAFETY: called during the user panel render, with its live `app`.
   unsafe { modal::draw_user_panel(&root, id, &on_event, app) }
}

#[cfg(test)]
mod tests {
   use phoenix_runtime::{
      Align,
      Justify,
      Layer,
      Motion,
      NodeExtras,
   };

   use super::*;

   fn boxed(height: Option<u32>, hover_shown: bool, children: Vec<PageNode>) -> PageNode {
      PageNode {
         key: 1,
         kind: PageKind::Box(Box::new(BoxStyle {
            row: false,
            gap: 3,
            align: Align::Start,
            justify: Justify::Start,
            wrap: false,
            fill: true,
            width: None,
            min_width: None,
            max_width: None,
            height,
            padding: (12, 1),
            margin: (0, 0),
            background: None,
            border: None,
            border_width: 1,
            radius: 0,
            opacity: 1.0,
            hover: None,
            pressable: false,
         })),
         children,
         extras: NodeExtras {
            hover_shown,
            ..NodeExtras::NONE
         },
      }
   }

   fn height(node: &PageNode) -> Option<u32> {
      style(node)?.height
   }

   #[test]
   fn a_box_takes_room_only_as_it_opens() {
      let root = boxed(Some(100), false, vec![
         boxed(Some(32), true, Vec::new()),
         boxed(Some(20), false, Vec::new()),
      ]);
      assert!((room(&root, 0.0) - 100.0).abs() < 0.01);
      assert!((room(&root, 1.0) - 132.0).abs() < 0.01);
      let half = opened(&root, 0.5, true);
      assert_eq!(height(&half), Some(116));
      assert_eq!(height(&half.children[0]), Some(16));
      assert_eq!(height(&half.children[1]), Some(20));
      assert!(!half.children[0].extras.hover_shown);
      let closing = opened(&root, 0.5, false);
      assert!(style(&closing.children[0]).is_some_and(|style| style.opacity <= 0.0));
   }

   #[test]
   fn a_box_that_opens_higher_changes_the_room() {
      let root = |high| boxed(Some(100), false, vec![boxed(Some(high), true, Vec::new())]);
      assert!(room_changes(&root(32), &root(80)));
      assert!(!room_changes(&root(32), &root(32)));
   }

   #[test]
   fn a_layer_shown_under_the_pointer_takes_no_room() {
      let mut star = boxed(Some(24), true, Vec::new());
      star.extras.layer = Some(Layer::default());
      let root = boxed(Some(100), false, vec![star]);
      assert!((room(&root, 1.0) - 100.0).abs() < 0.01);
      assert!(opened(&root, 1.0, true).children[0].extras.hover_shown);
   }

   #[test]
   fn a_see_through_root_is_down() {
      let mut root = boxed(Some(100), false, Vec::new());
      if let PageKind::Box(style) = &mut root.kind {
         style.opacity = 0.0;
      }
      assert!(room(&root, 1.0) <= 0.0);
   }

   #[test]
   fn a_turn_back_starts_from_where_it_was() {
      let start = Instant::now();
      let mut held = Held {
         id:    1,
         root:  boxed(Some(1), false, Vec::new()),
         from:  0.0,
         open:  false,
         since: start,
      };
      let at = |ms| start + Duration::from_millis(ms);
      assert!(held.aim(true, at(300)));
      let half = held.share(at(350));
      assert!(half > 0.1 && half < 0.9);
      assert!(held.aim(false, at(350)));
      assert!((held.share(at(350)) - half).abs() < 0.01);
      assert!(!held.aim(false, at(560)));
      assert!(held.share(at(560)) < 0.01);
   }

   #[test]
   fn zoom_leaves_lines_one_pixel_wide() {
      let mut root = boxed(Some(100), false, Vec::new());
      zoomed(&mut root, 1.5);
      let style = style(&root).unwrap();
      assert_eq!((style.height, style.padding, style.border_width), (Some(150), (18, 1), 1));
   }

   #[test]
   fn zoom_reaches_every_length() {
      let of = |kind| {
         let mut node = boxed(None, false, Vec::new());
         node.kind = kind;
         zoomed(&mut node, 1.5);
         node.kind
      };
      assert!(matches!(
         of(PageKind::PickedImage {
            url:    String::new(),
            width:  100,
            height: 50,
         }),
         PageKind::PickedImage {
            width: 150,
            height: 75,
            ..
         }
      ));
      assert!(matches!(
         of(PageKind::ServerIcon {
            guild: 1,
            size:  20,
         }),
         PageKind::ServerIcon {
            guild: 1,
            size:  30,
         }
      ));
      assert!(matches!(
         of(PageKind::Scroll {
            max_height: Some(200),
            columns:    1,
         }),
         PageKind::Scroll {
            max_height: Some(300),
            columns:    1,
         }
      ));
      let turning = |kind| {
         let mut node = boxed(None, false, Vec::new());
         node.extras.motion = Some(Motion {
            kind,
            frames: vec![(0.0, 0.0), (1.0, 10.0)],
            ms: 100,
            delay_ms: 0,
            around: (0.5, 0.5),
         });
         zoomed(&mut node, 1.5);
         node.extras.motion.unwrap().frames[1].1
      };
      assert!((turning(MotionKind::ShiftX) - 15.0).abs() < 0.01);
      assert!((turning(MotionKind::Rotate) - 10.0).abs() < 0.01);
   }
}
