//! Opening pictures and videos for plugins (wasm `ui.open-media`, JS
//! `phoenix.ui.openMediaViewer`), and the magnifier plugins like `ImageZoom`
//! set on Discord's viewer (`ui.set-media-lens`, `phoenix.ui.setMediaLens`).
//!
//! Discord's own viewer can't take an arbitrary list: the desktop crate turns
//! a six-variant request (attachment, avatar, galleries of embeds and the
//! like) into a `Result<ViewerStart, _>` in one function that calls every
//! `ops/media_viewer.rs` op, and each of its callers then mounts the
//! `discord_desktop_media_viewer::view::Viewer` itself with its own window and
//! app. No one function takes a finished `ViewerStart` and opens it. So the
//! items open in a native page modal instead: the current picture fitted to
//! the page, Previous and Next to step through the list, and Copy Link and
//! Open in Browser. GPUI's `img` draws pictures but not video, so a video
//! shows a line pointing at the browser. The lens needs a render hook in
//! Discord's `Viewer` and still answers `not-found-in-this-build`.

use std::sync::{
   Arc,
   Mutex,
   PoisonError,
   atomic::{
      AtomicU64,
      Ordering,
   },
};

use phoenix_runtime::{
   Align,
   MediaItem,
   MediaKind,
   MediaLens,
   PageKind,
   PageNode,
   Space,
   TextStyle,
   UiRefusal,
};

use crate::modal::{
   ModalButton,
   ModalSection,
   PageModalSpec,
};

/// The box a picture is fitted into, in logical pixels, which sits inside a
/// large page modal's body.
const FIT_WIDTH: u32 = 720;
const FIT_HEIGHT: u32 = 480;

/// Tree ids for viewer pages, above the ones wasm pages count up from 1 and
/// the theme settings dialogs' from `1 << 62`.
static NEXT_TREE: AtomicU64 = AtomicU64::new(3 << 61);

/// The list on screen and where in it the page is.
struct Shown {
   page:  u64,
   tree:  u64,
   items: Arc<[MediaItem]>,
   index: usize,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

fn shown() -> std::sync::MutexGuard<'static, Option<Shown>> {
   SHOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `width` by `height` scaled down, never up, to fit `max_width` by
/// `max_height` with its aspect ratio kept. An unknown size fills the box.
fn fit(size: Option<(u32, u32)>, max_width: u32, max_height: u32) -> (u32, u32) {
   let Some((width, height)) = size.filter(|&(w, h)| w > 0 && h > 0) else {
      return (max_width, max_height);
   };
   if width <= max_width && height <= max_height {
      return (width, height);
   }
   let scale = f64::min(
      f64::from(max_width) / f64::from(width),
      f64::from(max_height) / f64::from(height),
   );
   // Both products are at most the box's sides, so the casts can't overflow.
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "positive and at most the box's sides"
   )]
   let scaled = |len: u32| ((f64::from(len) * scale).round() as u32).max(1);
   (scaled(width).min(max_width), scaled(height).min(max_height))
}

/// The page's title for item `index` of `count`.
fn title(kind: MediaKind, index: usize, count: usize) -> String {
   let noun = match kind {
      MediaKind::Image => "Image",
      MediaKind::Video => "Video",
   };
   if count > 1 {
      format!("{noun} {} of {count}", index + 1)
   } else {
      noun.to_owned()
   }
}

/// The index `step` away from `index` in a list of `count`, wrapping round.
const fn stepped(index: usize, count: usize, step: isize) -> usize {
   if count == 0 {
      return 0;
   }
   let count = count.cast_signed();
   (index.cast_signed() + step).rem_euclid(count) as usize
}

const fn text(key: u32, text: String, style: TextStyle) -> PageNode {
   PageNode {
      key,
      kind: PageKind::Text {
         text,
         style,
         color: None,
      },
      children: Vec::new(),
   }
}

fn button(label: &str, primary: bool, on_press: impl Fn() + Send + Sync + 'static) -> ModalButton {
   ModalButton {
      label: label.to_owned(),
      icon: None,
      size: None,
      danger: false,
      primary,
      on_press: Arc::new(on_press),
   }
}

/// `url` with a Discord CDN `size` raised to the largest, so Copy Link and
/// Open in Browser give the full picture the page may show smaller.
fn full_size(url: &str) -> String {
   const CDNS: [&str; 2] = ["https://cdn.discordapp.com/", "https://media.discordapp.net/"];
   let Some((base, query)) = url.split_once('?') else {
      return url.to_owned();
   };
   if !CDNS.iter().any(|cdn| base.starts_with(cdn)) {
      return url.to_owned();
   }
   let query = query
      .split('&')
      .map(|pair| {
         match pair.strip_prefix("size=") {
            Some(size) if !size.is_empty() && size.bytes().all(|b| b.is_ascii_digit()) => "size=4096",
            _ => pair,
         }
      })
      .collect::<Vec<_>>()
      .join("&");
   format!("{base}?{query}")
}

/// Runs `with` on the item on screen, if page `page` is still the viewer.
fn with_current(page: u64, with: impl FnOnce(&MediaItem)) {
   let item = shown()
      .as_ref()
      .filter(|shown| shown.page == page)
      .and_then(|shown| shown.items.get(shown.index).cloned());
   if let Some(item) = item {
      with(&item);
   }
}

/// Moves page `page` by `step` items and redraws it.
fn step(page: u64, step: isize) {
   let spec = {
      let mut guard = shown();
      let Some(shown) = guard.as_mut().filter(|shown| shown.page == page) else {
         return;
      };
      shown.index = stepped(shown.index, shown.items.len(), step);
      let built = spec(shown.page, shown.tree, &shown.items, shown.index);
      drop(guard);
      built
   };
   if !crate::modal::replace_page(page, spec) {
      forget(page);
   }
}

fn forget(page: u64) {
   let mut guard = shown();
   if guard.as_ref().is_some_and(|shown| shown.page == page) {
      *guard = None;
   }
}

/// The page for item `index` of `items`, as page id `page` (0 while it opens,
/// which no page has, so its buttons do nothing until [`open`] records it).
fn spec(page: u64, tree: u64, items: &[MediaItem], index: usize) -> PageModalSpec {
   let item = &items[index];
   let body = match item.kind {
      MediaKind::Image => {
         let size = item.width.zip(item.height);
         let (width, height) = fit(size, FIT_WIDTH, FIT_HEIGHT);
         PageNode {
            key:      1,
            kind:     PageKind::Image {
               url: item.url.clone(),
               width,
               height,
            },
            children: Vec::new(),
         }
      },
      MediaKind::Video => text(
         1,
         "Videos play in your browser: use Open in Browser.".to_owned(),
         TextStyle::Body,
      ),
   };
   let root = PageNode {
      key:      0,
      kind:     PageKind::Column {
         gap:   Space::Sm,
         align: Align::Center,
      },
      children: vec![body, text(2, item.url.clone(), TextStyle::Muted)],
   };
   let mut footer = Vec::with_capacity(4);
   if items.len() > 1 {
      footer.push(button("Previous", false, move || step(page, -1)));
      footer.push(button("Next", false, move || step(page, 1)));
   }
   footer.push(button("Copy Link", false, move || {
      with_current(page, |item| {
         if let Err(err) = phoenix_ui_desktop::copy(&full_size(&item.url)) {
            log::warn!("media viewer: copy: {err}");
         }
      });
   }));
   footer.push(button("Open in Browser", true, move || {
      with_current(page, |item| {
         if let Err(err) = phoenix_ui_desktop::open_url(&full_size(&item.url)) {
            log::warn!("media viewer: open {}: {err}", item.url);
         }
      });
   }));
   PageModalSpec {
      title:    title(item.kind, index, items.len()),
      sections: vec![
         ModalSection::Tree {
            page: tree,
            root,
            on_event: Arc::new(|_| {}),
         },
         ModalSection::Footer(footer),
      ],
      frames:   Vec::new(),
   }
}

/// Opens `items` at `index` in a native page. `Failed` for an empty list, an
/// index past its end or a URL that isn't http(s); `not-found-in-this-build`
/// where the modal or image drawing isn't hooked.
pub fn open(items: &[MediaItem], index: usize) -> Result<(), UiRefusal> {
   if index >= items.len() {
      return Err(UiRefusal::Failed);
   }
   if items.iter().any(|item| {
      let url = item.url.trim();
      !(url.starts_with("https://") || url.starts_with("http://"))
   }) {
      return Err(UiRefusal::Failed);
   }
   if !crate::modal::hooked() {
      return Err(UiRefusal::NotFoundInThisBuild);
   }
   let items: Arc<[MediaItem]> = items.into();
   let tree = NEXT_TREE.fetch_add(1, Ordering::Relaxed);
   // The buttons need the page's id, which only opening gives, so the page
   // opens with inert buttons and is swapped for the real one straight after.
   let page = crate::modal::open_page_closing(
      spec(0, tree, &items, index),
      Some(Arc::new(|| *shown() = None)),
   );
   let ready = spec(page, tree, &items, index);
   *shown() = Some(Shown {
      page,
      tree,
      items,
      index,
   });
   if !crate::modal::replace_page(page, ready) {
      forget(page);
   }
   Ok(())
}

/// Puts a lens on Discord's viewer as `id`. That viewer has no render hook,
/// so there is nothing to draw it on.
pub const fn lens_added(_id: u64, _lens: MediaLens) -> Result<(), UiRefusal> {
   Err(UiRefusal::NotFoundInThisBuild)
}

/// Drops lens `id`. None is ever held, see [`lens_added`].
pub const fn lens_removed(_id: u64) {}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn full_size_raises_cdn_sizes_only() {
      assert_eq!(
         full_size("https://cdn.discordapp.com/avatars/1/a.webp?size=1024&animated=true"),
         "https://cdn.discordapp.com/avatars/1/a.webp?size=4096&animated=true"
      );
      assert_eq!(full_size("https://example.com/a.png?size=512"), "https://example.com/a.png?size=512");
      assert_eq!(full_size("https://cdn.discordapp.com/a.png"), "https://cdn.discordapp.com/a.png");
   }

   #[test]
   fn fit_keeps_small_pictures() {
      assert_eq!(fit(Some((300, 200)), 720, 480), (300, 200));
   }

   #[test]
   fn fit_scales_down_keeping_ratio() {
      assert_eq!(fit(Some((1440, 480)), 720, 480), (720, 240));
      assert_eq!(fit(Some((1000, 2000)), 720, 480), (240, 480));
   }

   #[test]
   fn fit_fills_box_when_unknown() {
      assert_eq!(fit(None, 720, 480), (720, 480));
      assert_eq!(fit(Some((0, 10)), 720, 480), (720, 480));
   }

   #[test]
   fn fit_never_rounds_to_zero() {
      assert_eq!(fit(Some((100_000, 1)), 720, 480), (720, 1));
   }

   #[test]
   fn stepping_wraps() {
      assert_eq!(stepped(0, 3, -1), 2);
      assert_eq!(stepped(2, 3, 1), 0);
      assert_eq!(stepped(1, 3, 1), 2);
      assert_eq!(stepped(0, 0, 1), 0);
   }

   #[test]
   fn titles_count_only_lists() {
      assert_eq!(title(MediaKind::Image, 0, 1), "Image");
      assert_eq!(title(MediaKind::Video, 1, 3), "Video 2 of 3");
   }
}
