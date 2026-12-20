//! Cutting and shrinking a screenshot.

/// Width, height and straight RGBA pixels.
pub type Picture = (u32, u32, Vec<u8>);

/// The part of a picture inside `[x, y, w, h]`, if any is.
pub fn cut((width, height, rgba): &Picture, [x, y, w, h]: [i32; 4]) -> Option<Picture> {
   let within = |at: i32, size: u32| u32::try_from(at).unwrap_or(0).min(size);
   let (left, top) = (within(x, *width), within(y, *height));
   let right = within(x.saturating_add(w), *width);
   let bottom = within(y.saturating_add(h), *height);
   if right <= left || bottom <= top {
      return None;
   }
   let row_bytes = (right - left) as usize * 4;
   let mut out = Vec::with_capacity(row_bytes * (bottom - top) as usize);
   for row in top..bottom {
      let start = (row as usize * *width as usize + left as usize) * 4;
      out.extend_from_slice(rgba.get(start..start + row_bytes)?);
   }
   Some((right - left, bottom - top, out))
}

/// A picture at `scale`, each pixel the mean of those it covers. `None` for
/// one without all its pixels.
#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   clippy::cast_precision_loss,
   reason = "a window's sides stay far inside what f32 counts exactly"
)]
pub fn shrink((width, height, rgba): &Picture, scale: f32) -> Option<Picture> {
   let pixels = *width as usize * *height as usize;
   if pixels == 0 || rgba.len() / 4 < pixels {
      return None;
   }
   let sized = |side: u32| ((side as f32 * scale).round() as u32).max(1);
   let (w, h) = (sized(*width), sized(*height));
   let span = |at: u32, to: u32, from: u32| {
      let start = u64::from(at) * u64::from(from) / u64::from(to);
      let end = (u64::from(at + 1) * u64::from(from) / u64::from(to)).max(start + 1);
      start as usize..end as usize
   };
   let mut out = Vec::with_capacity(w as usize * h as usize * 4);
   for y in 0..h {
      for x in 0..w {
         let mut sum = [0u32; 4];
         let mut count = 0;
         for row in span(y, h, *height) {
            for column in span(x, w, *width) {
               let at = (row * *width as usize + column) * 4;
               for (total, value) in sum.iter_mut().zip(&rgba[at..at + 4]) {
                  *total += u32::from(*value);
               }
               count += 1;
            }
         }
         out.extend(sum.map(|total| (total / count) as u8));
      }
   }
   Some((w, h, out))
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn cuts_to_what_the_window_has() {
      let picture = (2, 2, (0..16).collect());
      assert_eq!(cut(&picture, [1, 0, 50, 1]), Some((1, 1, vec![4, 5, 6, 7])));
      assert_eq!(cut(&picture, [2, 0, 5, 5]), None);
   }

   #[test]
   fn shrinks_by_the_mean() {
      let pixels = [[0, 0, 0, 255], [100, 50, 10, 255], [0, 0, 0, 255], [
         100, 50, 10, 255,
      ]];
      let picture = (2, 2, pixels.as_flattened().to_vec());
      assert_eq!(
         shrink(&picture, 0.5),
         Some((1, 1, vec![50, 25, 5, 255]))
      );
      assert_eq!(shrink(&(0, 0, Vec::new()), 0.5), None);
      assert_eq!(shrink(&(2, 2, vec![0; 15]), 0.5), None);
   }
}
