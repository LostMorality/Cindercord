//! The words of a notification, in the markup of Unity's text that XSOverlay
//! draws.

/// Replaces what `read` makes of the text from each `<`, which returns how
/// long the token there is and what goes in its place.
fn replace(text: &str, read: impl Fn(&str) -> Option<(usize, String)>) -> String {
   let mut out = String::with_capacity(text.len());
   let mut rest = text;
   while let Some(at) = rest.find('<') {
      out.push_str(&rest[..at]);
      rest = &rest[at..];
      let length = if let Some((length, new)) = read(rest) {
         out.push_str(&new);
         length
      } else {
         out.push('<');
         1
      };
      rest = &rest[length..];
   }
   out + rest
}

/// The number at the start of `text`, before its `>`, and how many digits it
/// has.
fn id(text: &str) -> Option<(&str, u64)> {
   let (digits, _) = text.split_once('>')?;
   (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
      .then(|| Some((digits, digits.parse().ok()?)))
      .flatten()
}

fn user_at(text: &str) -> Option<(usize, u64)> {
   let rest = text.strip_prefix("<@")?;
   let rest = rest.strip_prefix('!').unwrap_or(rest);
   let (digits, user) = id(rest)?;
   (17..=20)
      .contains(&digits.len())
      .then(|| (text.len() - rest.len() + digits.len() + 1, user))
}

fn channel_at(text: &str) -> Option<(usize, u64)> {
   let (digits, channel) = id(text.strip_prefix("<#")?)?;
   Some((digits.len() + 3, channel))
}

/// What `find` reads from `text`, each once.
fn found(text: &str, find: impl Fn(&str) -> Option<(usize, u64)>) -> Vec<u64> {
   let mut ids = text
      .match_indices('<')
      .filter_map(|(at, _)| Some(find(&text[at..])?.1))
      .collect::<Vec<_>>();
   ids.sort_unstable();
   ids.dedup();
   ids
}

pub fn users_in(text: &str) -> Vec<u64> {
   found(text, user_at)
}

pub fn channels_in(text: &str) -> Vec<u64> {
   found(text, channel_at)
}

pub fn name_users(text: &str, color: &str, name: impl Fn(u64) -> String) -> String {
   replace(text, |rest| {
      let (length, user) = user_at(rest)?;
      Some((length, format!("<color=#{color}><b>@{}</color></b>", name(user))))
   })
}

/// Leaves a channel that isn't known as it is.
pub fn name_channels(text: &str, color: &str, name: impl Fn(u64) -> Option<String>) -> String {
   replace(text, |rest| {
      let (length, channel) = channel_at(rest)?;
      Some((length, format!("<b><color=#{color}>#{}</color></b>", name(channel)?)))
   })
}

pub fn name_emoji(text: &str) -> String {
   replace(text, |rest| {
      let inner = rest.strip_prefix('<')?;
      let inner = inner.strip_prefix('a').filter(|inner| inner.starts_with(':')).unwrap_or(inner);
      let (name, after) = inner.strip_prefix(':')?.split_once(':')?;
      let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
      let (digits, _) = after.split_once('>')?;
      let number = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
      (number && !name.is_empty() && name.bytes().all(word))
         .then(|| (rest.len() - after.len() + digits.len() + 1, format!(":{name}:")))
   })
}

/// `content` as long as the original counts it.
fn length(content: &str) -> usize {
   content.encode_utf16().count()
}

pub fn height(content: &str) -> u32 {
   match length(content) {
      0..=100 => 100,
      101..=200 => 150,
      201..=300 => 200,
      _ => 250,
   }
}

pub fn timeout(content: &str) -> u32 {
   match length(content) {
      0..=100 => 3,
      101..=200 => 4,
      201..=300 => 5,
      _ => 6,
   }
}

pub fn quoted(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for c in text.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\n' => out.push_str("\\n"),
         '\r' => out.push_str("\\r"),
         '\t' => out.push_str("\\t"),
         c if c.is_control() && c.is_ascii() => {
            out.push_str(&format!("\\u{:04x}", u32::from(c)));
         },
         c => out.push(c),
      }
   }
   out.push('"');
   out
}
