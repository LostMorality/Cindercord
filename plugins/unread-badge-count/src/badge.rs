//! The number badge, as an icon with the digits cut out of it. The host draws
//! an icon in one color.

/// How wide and tall a letter is, and how far apart two are.
const WIDTH: f32 = 5.0;
const HEIGHT: f32 = 8.0;
const GAP: f32 = 0.6;
/// The most room letters take across the badge.
const ROOM: f32 = 12.6;

const fn stroke(letter: char) -> &'static str {
   match letter {
      '0' => "M.75 2.5a1.75 1.75 0 0 1 3.5 0v3a1.75 1.75 0 0 1-3.5 0z",
      '1' => "M.9 2.1 2.9.9V8",
      '2' => "M.75 2.5a1.75 1.75 0 1 1 3.2 1L1 7.25h3.6",
      '3' => "M.8 1.7A1.65 1.65 0 1 1 2.4 3.9 1.7 1.7 0 1 1 .7 6.1",
      '4' => "M3.5 8V1L.7 5.7h4.2",
      '5' => "M4.2.75H1.3L1 3.9a1.75 1.75 0 1 1-.2 2.2",
      '6' => "M3.6.4 1.1 4.6M.75 5.5a1.75 1.75 0 1 1 3.5 0 1.75 1.75 0 0 1-3.5 0z",
      '7' => "M.6.75h3.6L1.9 8",
      '8' => {
         "M2.5.75a1.6 1.6 0 1 1 0 3.2 1.6 1.6 0 1 1 0-3.2zM2.5 3.9a1.7 1.7 0 1 1 0 3.4 1.7 1.7 0 1 \
          1 0-3.4z"
      },
      '9' => "M1.4 7.6 3.9 3.4M4.25 2.5a1.75 1.75 0 1 1-3.5 0 1.75 1.75 0 0 1 3.5 0z",
      '+' => "M2.5 2v4.4M.3 4.2h4.4",
      _ => "",
   }
}

/// A round badge that says `text`, of digits and plus signs.
pub fn svg(text: &str) -> String {
   let count = text.chars().count() as f32;
   let wide = count * WIDTH + (count - 1.0) * GAP;
   let scale = (ROOM / wide).min(1.0);
   let (left, top) = (8.0 - wide * scale / 2.0, 8.0 - HEIGHT * scale / 2.0);
   let letters = text
      .chars()
      .zip(0u8..)
      .map(|(letter, at)| {
         format!(
            r#"<path transform="translate({} 0)" d="{}"/>"#,
            f32::from(at) * (WIDTH + GAP),
            stroke(letter)
         )
      })
      .collect::<String>();
   format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><mask id="a"><path fill="#fff" d="M0 0h16v16H0z"/><g fill="none" stroke="#000" stroke-width="1.5" transform="translate({left} {top}) scale({scale})">{letters}</g></mask><rect width="16" height="16" rx="8" mask="url(#a)"/></svg>"##
   )
}
