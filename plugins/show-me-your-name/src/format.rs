//! The name format, like `{custom, friend, nick} [{display}] (@{user})`, and
//! the colors of its names.

/// Which name a placeholder stands for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
   Custom,
   Friend,
   Nick,
   Display,
   User,
}

impl Kind {
   fn parse(name: &str) -> Option<Self> {
      Some(match name.to_ascii_lowercase().as_str() {
         "custom" => Self::Custom,
         "friend" => Self::Friend,
         "nick" => Self::Nick,
         "display" => Self::Display,
         "user" => Self::User,
         _ => return None,
      })
   }
}

/// One name of a format.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Item {
   prefix: String,
   suffix: String,
   /// The first of these a person has is shown.
   kinds:  Vec<Kind>,
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Template(Vec<Item>);

/// A name to show, with what goes around it when it isn't the first.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Part {
   pub kind:   Kind,
   pub name:   String,
   pub prefix: String,
   pub suffix: String,
}

const MOST_NAMES: usize = 4;
const MOST_AFFIX: usize = 3;

/// `text` at its spaces, except those after a comma.
fn split(text: &str) -> Vec<String> {
   let mut items = Vec::new();
   let mut item = String::new();
   let mut spaces = String::new();
   for letter in text.trim().chars() {
      if letter.is_whitespace() {
         spaces.push(letter);
         continue;
      }
      if !spaces.is_empty() {
         if item.ends_with(',') {
            item.push_str(&spaces);
         } else {
            items.push(std::mem::take(&mut item));
         }
         spaces.clear();
      }
      item.push(letter);
   }
   items.push(item);
   items
}

impl Item {
   fn parse(text: &str) -> Option<Self> {
      let (prefix, rest) = text.split_once('{')?;
      let (names, suffix) = rest.split_once('}')?;
      let kinds = names
         .split(',')
         .map(|name| Kind::parse(name.trim()))
         .collect::<Option<Vec<_>>>()?;
      let affix = |text: &str| {
         text.chars().count() <= MOST_AFFIX
            && text.chars().all(|letter| {
               !letter.is_alphanumeric() && !letter.is_whitespace() && !"{}".contains(letter)
            })
      };
      (kinds.len() <= 5 && affix(prefix) && affix(suffix)).then(|| {
         Self {
            prefix: prefix.to_owned(),
            suffix: suffix.to_owned(),
            kinds,
         }
      })
   }
}

impl Template {
   /// `None` for a format the original wouldn't take.
   pub fn parse(text: &str) -> Option<Self> {
      if text.trim().is_empty() {
         return Some(Self::default());
      }
      let items = split(text)
         .iter()
         .map(|item| Item::parse(item))
         .collect::<Option<Vec<_>>>()?;
      (items.len() <= MOST_NAMES).then_some(Self(items))
   }

   /// The names a person gets, first to last. `name` is what they have of a
   /// kind, and their username when nothing else is there.
   pub fn names(&self, name: impl Fn(Kind) -> Option<String>, unique: bool) -> Vec<Part> {
      let mut parts = self
         .0
         .iter()
         .filter_map(|item| {
            item.kinds.iter().find_map(|&kind| {
               Some(Part {
                  kind,
                  name: name(kind).filter(|name| !name.is_empty())?,
                  prefix: item.prefix.clone(),
                  suffix: item.suffix.clone(),
               })
            })
         })
         .collect::<Vec<_>>();
      if parts.is_empty() {
         parts.extend(name(Kind::User).map(|name| {
            Part {
               kind: Kind::User,
               name,
               prefix: String::new(),
               suffix: String::new(),
            }
         }));
      }
      if unique {
         without_doubles(parts)
      } else {
         parts
      }
   }
}

pub fn same(one: &str, other: &str) -> bool {
   one.to_lowercase() == other.to_lowercase()
}

/// Drops the later of two equal names, or the earlier when the later one is the
/// username and there are other names.
fn without_doubles(parts: Vec<Part>) -> Vec<Part> {
   let several = parts.iter().any(|part| !same(&part.name, &parts[0].name));
   let mut parts = parts.into_iter().map(Some).collect::<Vec<_>>();
   for late in (1..parts.len()).rev() {
      for early in (0..late).rev() {
         let (Some(one), Some(other)) = (&parts[late], &parts[early]) else {
            continue;
         };
         if same(&one.name, &other.name) {
            let gone = if one.kind == Kind::User && several {
               early
            } else {
               late
            };
            parts[gone] = None;
         }
      }
   }
   parts.into_iter().flatten().collect()
}

/// CSS's basic color names.
const NAMED: [(&str, u32); 18] = [
   ("aqua", 0x0000_FFFF),
   ("black", 0x0000_0000),
   ("blue", 0x0000_00FF),
   ("cyan", 0x0000_FFFF),
   ("fuchsia", 0x00FF_00FF),
   ("gray", 0x0080_8080),
   ("green", 0x0000_8000),
   ("lime", 0x0000_FF00),
   ("maroon", 0x0080_0000),
   ("navy", 0x0000_0080),
   ("olive", 0x0080_8000),
   ("orange", 0x00FF_A500),
   ("purple", 0x0080_0080),
   ("red", 0x00FF_0000),
   ("silver", 0x00C0_C0C0),
   ("teal", 0x0000_8080),
   ("white", 0x00FF_FFFF),
   ("yellow", 0x00FF_FF00),
];

/// `text` as `0xRRGGBB`: `#rgb`, `#rrggbb`, `rgb(r, g, b)` or a basic name.
fn css(text: &str) -> Option<u32> {
   if let Some(hex) = text.strip_prefix('#') {
      let digits = u32::from_str_radix(hex, 16).ok()?;
      return match hex.len() {
         3 => {
            let part = |shift: u32| ((digits >> shift) & 0xF) * 0x11;
            Some(part(8) << 16 | part(4) << 8 | part(0))
         },
         6 => Some(digits),
         _ => None,
      };
   }
   let text = text.to_ascii_lowercase();
   if let Some(parts) = text
      .strip_prefix("rgb(")
      .and_then(|text| text.strip_suffix(')'))
   {
      let parts = parts
         .split([',', ' '])
         .filter(|part| !part.is_empty())
         .map(|part| part.parse::<u8>().ok().map(u32::from))
         .collect::<Option<Vec<_>>>()?;
      return match parts[..] {
         [red, green, blue] => Some(red << 16 | green << 8 | blue),
         _ => None,
      };
   }
   NAMED
      .iter()
      .find(|(name, _)| *name == text)
      .map(|&(_, color)| color)
}

/// `color` brighter or darker by `percent`, unless that leaves plain black or
/// white.
fn adjust(color: u32, percent: i32) -> u32 {
   let part = |shift: u32| {
      let part = f64::from((color >> shift) & 0xFF);
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "held to a byte"
      )]
      let part = (part + (part * f64::from(percent) / 100.0).round()).clamp(0.0, 255.0) as u32;
      part << shift
   };
   let adjusted = part(16) | part(8) | part(0);
   if matches!(adjusted, 0 | 0x00FF_FFFF) {
      color
   } else {
      adjusted
   }
}

/// What a color setting makes of `role`, the color of someone's top role, as
/// `0xAARRGGBB`. `None` for the theme's own.
pub fn color(setting: &str, role: Option<u32>) -> Option<u32> {
   let setting = setting.trim();
   let color = if setting
      .get(..4)
      .is_some_and(|start| start.eq_ignore_ascii_case("role"))
   {
      let percent = &setting[4..];
      let role = role?;
      if percent.is_empty() {
         role
      } else {
         let percent = percent
            .parse::<i32>()
            .ok()
            .filter(|percent| (-100..=100).contains(percent))?;
         adjust(role, percent)
      }
   } else {
      css(setting)?
   };
   Some(0xFF00_0000 | color)
}

#[cfg(test)]
mod tests {
   use super::*;

   const DEFAULT: &str = "{custom, friend, nick} [{display}] (@{user})";

   fn shown(format: &str, unique: bool, nick: &str, display: &str, user: &str) -> Vec<String> {
      let find = |kind: Kind| {
         let name = match kind {
            Kind::Nick => nick,
            Kind::Display => display,
            Kind::User => user,
            Kind::Custom | Kind::Friend => "",
         };
         (!name.is_empty()).then(|| name.to_owned())
      };
      Template::parse(format)
         .unwrap()
         .names(find, unique)
         .into_iter()
         .map(|part| format!("{}{}{}", part.prefix, part.name, part.suffix))
         .collect()
   }

   #[test]
   fn writes_the_default_format() {
      assert_eq!(shown(DEFAULT, true, "Nick", "Name", "user"), [
         "Nick", "[Name]", "(@user)"
      ]);
      assert_eq!(shown(DEFAULT, true, "", "", "user"), ["(@user)"]);
      assert_eq!(shown("", true, "Nick", "Name", "user"), ["user"]);
   }

   #[test]
   fn drops_equal_names() {
      assert_eq!(shown(DEFAULT, true, "", "User", "user"), ["[User]"]);
      assert_eq!(shown(DEFAULT, false, "", "User", "user"), [
         "[User]", "(@user)"
      ]);
      assert_eq!(shown(DEFAULT, true, "user", "Name", "user"), [
         "[Name]", "(@user)"
      ]);
   }

   #[test]
   fn refuses_what_the_original_does() {
      assert!(Template::parse("{nick} {what}").is_none());
      assert!(Template::parse("ab{nick}").is_none());
      assert!(Template::parse("{nick} {nick} {nick} {nick} {nick}").is_none());
      assert!(Template::parse("name").is_none());
   }

   #[test]
   fn reads_colors() {
      assert_eq!(color("Role", Some(0x0064_6464)), Some(0xFF64_6464));
      assert_eq!(color("role-25", Some(0x0064_6464)), Some(0xFF4B_4B4B));
      assert_eq!(color("Role+15", Some(0x0064_6464)), Some(0xFF73_7373));
      assert_eq!(color("Role-25", None), None);
      assert_eq!(color("Role*2", Some(1)), None);
      assert_eq!(color("#f0b232", None), Some(0xFFF0_B232));
      assert_eq!(color("#abc", None), Some(0xFFAA_BBCC));
      assert_eq!(color("rgb(1, 2, 3)", None), Some(0xFF01_0203));
      assert_eq!(color("Red", None), Some(0xFFFF_0000));
      assert_eq!(color("what", None), None);
   }
}
