//! Just enough HTML reading to find elements by class and take their
//! attributes.

pub struct Tag<'a> {
   pub name: &'a str,
   attrs:    Vec<(&'a str, String)>,
   closing:  bool,
   start:    usize,
   end:      usize,
}

impl Tag<'_> {
   pub fn attr(&self, name: &str) -> Option<&str> {
      self
         .attrs
         .iter()
         .find(|(key, _)| key.eq_ignore_ascii_case(name))
         .map(|(_, value)| value.as_str())
   }

   pub fn has_class(&self, class: &str) -> bool {
      self
         .attr("class")
         .is_some_and(|classes| classes.split_ascii_whitespace().any(|each| each == class))
   }
}

/// The first element whose opening tag passes `test`, and the HTML inside it.
pub fn find<'a>(html: &'a str, test: impl Fn(&Tag<'_>) -> bool) -> Option<(Tag<'a>, &'a str)> {
   let mut at = 0;
   while let Some(tag) = next_tag(html, at) {
      if !tag.closing && test(&tag) {
         let inner = inside(html, &tag);
         return Some((tag, inner));
      }
      at = tag.end;
   }
   None
}

fn inside<'a>(html: &'a str, tag: &Tag<'_>) -> &'a str {
   if tag.name.eq_ignore_ascii_case("img") {
      return "";
   }
   let mut depth = 1_usize;
   let mut at = tag.end;
   while let Some(next) = next_tag(html, at) {
      at = next.end;
      if !next.name.eq_ignore_ascii_case(tag.name) {
         continue;
      }
      if next.closing {
         depth -= 1;
         if depth == 0 {
            return &html[tag.end..next.start];
         }
      } else {
         depth += 1;
      }
   }
   &html[tag.end..]
}

fn next_tag(html: &str, from: usize) -> Option<Tag<'_>> {
   let bytes = html.as_bytes();
   let mut at = from;
   loop {
      at += html.get(at..)?.find('<')?;
      let rest = &html[at..];
      if rest.starts_with("<!--") {
         at += rest.find("-->")? + 3;
         continue;
      }
      let closing = rest.starts_with("</");
      let start = at + 1 + usize::from(closing);
      if !bytes.get(start).is_some_and(u8::is_ascii_alphabetic) {
         at += 1;
         continue;
      }
      let name = word(html, start, b"/>");
      let mut tag = Tag {
         name,
         attrs: Vec::new(),
         closing,
         start: at,
         end: start + name.len(),
      };
      read_attrs(html, &mut tag);
      if !closing
         && (name.eq_ignore_ascii_case("script") || name.eq_ignore_ascii_case("style"))
         && let Some(close) = html.get(tag.end..).and_then(|rest| rest.find("</"))
      {
         tag.end += close;
      }
      return Some(tag);
   }
}

fn read_attrs<'a>(html: &'a str, tag: &mut Tag<'a>) {
   let bytes = html.as_bytes();
   let mut at = tag.end;
   while let Some(&byte) = bytes.get(at) {
      if byte == b'>' {
         tag.end = at + 1;
         return;
      }
      if byte == b'/' || byte.is_ascii_whitespace() {
         at += 1;
         continue;
      }
      let key = word(html, at, b"=/>");
      at = skip_space(bytes, at + key.len().max(1));
      let mut value = "";
      if bytes.get(at) == Some(&b'=') {
         at = skip_space(bytes, at + 1);
         match bytes.get(at) {
            Some(&quote @ (b'"' | b'\'')) => {
               let rest = &html[at + 1..];
               let len = rest.find(char::from(quote)).unwrap_or(rest.len());
               value = &rest[..len];
               at += len + 2;
            },
            _ => {
               value = word(html, at, b">");
               at += value.len();
            },
         }
      }
      tag.attrs.push((key, unescape(value)));
   }
   tag.end = html.len();
}

fn skip_space(bytes: &[u8], mut at: usize) -> usize {
   while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
      at += 1;
   }
   at
}

/// What follows `from` up to a space or one of `stops`.
fn word<'a>(html: &'a str, from: usize, stops: &[u8]) -> &'a str {
   let rest = html.get(from..).unwrap_or_default();
   let len = rest
      .bytes()
      .position(|byte| byte.is_ascii_whitespace() || stops.contains(&byte))
      .unwrap_or(rest.len());
   &rest[..len]
}

fn unescape(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   let mut rest = text;
   while let Some(at) = rest.find('&') {
      out.push_str(&rest[..at]);
      rest = &rest[at..];
      let entity = rest
         .find(';')
         .filter(|end| *end <= 10)
         .and_then(|end| Some((entity(&rest[1..end])?, end + 1)));
      let (decoded, len) = entity.unwrap_or(('&', 1));
      out.push(decoded);
      rest = &rest[len..];
   }
   out.push_str(rest);
   out
}

fn entity(name: &str) -> Option<char> {
   if let Some(number) = name.strip_prefix('#') {
      let code = match number.strip_prefix(['x', 'X']) {
         Some(hex) => u32::from_str_radix(hex, 16).ok()?,
         None => number.parse().ok()?,
      };
      return char::from_u32(code);
   }
   Some(match name {
      "amp" => '&',
      "quot" => '"',
      "apos" => '\'',
      "lt" => '<',
      "gt" => '>',
      "nbsp" => '\u{a0}',
      _ => return None,
   })
}
