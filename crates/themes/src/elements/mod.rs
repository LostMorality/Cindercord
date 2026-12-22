//! Element rules: the CSS rules of a `.theme.css` that name Discord's elements.
//!
//! Their selectors name elements by the IDs on their path, and the desktop
//! runtime applies them as each element is laid out or painted.
//! `docs/element-rules.md` is the language.
//!
//! A mistake costs what it costs in CSS: the declaration, rule or at-rule is
//! left out and named with its line in [`Elements::problems`], and the rest
//! loads.

mod calc;
pub mod props;
pub mod rules;
pub mod selector;
mod web;

use std::{
   fmt,
   sync::Arc,
};

use crate::{
   ThemeSpec,
   css::{
      MAX_MEDIA_DEPTH,
      Scope,
      ThemeMode,
      Vars,
      classify_media,
      global_scope,
      may_be_page_picture,
      strip_important,
   },
   elements::{
      props::{
         Block,
         Edges,
         Len,
         Prop,
         accepts,
         declaration,
         quoted,
      },
      rules::{
         Index,
         Rule,
         with_derived,
      },
      selector::{
         Selector,
         Target,
      },
      web::{
         Surface,
         When,
      },
   },
   read::{
      Lines,
      Said,
      Statement,
      blank_comments,
      declarations,
      list,
      statements,
   },
};

/// The element rules of one mode, ready to apply.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
   pub rules: Vec<Rule>,
   pub index: Index,
}

impl Sheet {
   /// The final radius shared by all four corners of the root box.
   #[must_use]
   pub fn root_radius(&self) -> Option<Len> {
      let root = Selector::parse("#root::box").ok()?;
      let mut corners = [None; 4];
      for rule in &self.rules {
         if rule.selector != root || rule.block != Block::Set {
            continue;
         }
         for prop in rule.props.iter() {
            if let Prop::Edge(Edges::Radius, corner, len) = prop {
               *corners.get_mut(usize::from(*corner))? = Some(match len {
                  Len::Dpx(0.0) => Len::Px(0.0),
                  _ => *len,
               });
            }
         }
      }
      corners[0].filter(|&len| corners == [Some(len); 4])
   }

   /// How many rules a sheet may have, one for each selector and each a
   /// color derives: some fifty times what Midnight and system24 have.
   const MOST: usize = 4096;
   /// How many properties its rules may hold together, each block's once.
   const MOST_PROPS: usize = 1 << 16;
   /// How many problems a sheet reports.
   const MOST_PROBLEMS: usize = 100;

   fn over() -> String {
      format!("a sheet has at most {} rules, one for each selector", Self::MOST)
   }
}

/// A theme's element rules: those in effect in each mode, read as the tokens
/// are (the sheet's own and those inside that mode's blocks, with that
/// mode's variables), and the at-rules that hold in both.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Elements {
   pub dark:     Sheet,
   pub light:    Sheet,
   pub faces:    Vec<Face>,
   /// What reading left out in either mode, once each.
   pub problems: Vec<Problem>,
}

/// An `@font-face`: the family a name stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
   pub family: String,
   pub src:    Src,
   pub line:   usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Src {
   /// `url("fonts/x.ttf")`, relative to the themes folder.
   Url(String),
   /// `local("Figtree")`: a family already there.
   Local(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
   /// Which of [`ThemeSpec::source`] it is in: 0 the theme's own, then what
   /// was merged onto it, such as Quick CSS.
   pub text: usize,
   pub line: usize,
   pub why:  String,
}

impl fmt::Display for Problem {
   fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
      write!(out, "line {}: {}", self.line, self.why)
   }
}

impl Elements {
   /// The root radius when it is the same in both modes.
   #[must_use]
   pub fn root_radius(&self) -> Option<Len> {
      self
         .dark
         .root_radius()
         .filter(|&len| self.light.root_radius() == Some(len))
   }

   /// The element rules of `texts`, read in turn as one sheet, with the
   /// variables of `spec`, whose tokens the token reader read from them.
   pub(crate) fn parse(texts: &[String], spec: &ThemeSpec) -> Self {
      let read = |mode| {
         let vars = spec.vars(mode);
         let mut reader = Reader {
            vars: Vars::new(&vars, mode),
            mode,
            text: 0,
            lines: Lines::default(),
            rules: Vec::new(),
            important: Vec::new(),
            within_dark: false,
            darkened: Vec::new(),
            count: 0,
            props: 0,
            faces: Vec::new(),
            problems: Vec::new(),
         };
         for (number, text) in texts.iter().enumerate() {
            reader.text = number;
            reader.read_text(text);
         }
         reader.rules.append(&mut reader.important);
         let rules = with_derived(reader.rules);
         let sheet = Sheet {
            index: Index::new(&rules),
            rules,
         };
         (sheet, reader.faces, reader.problems)
      };
      let (dark, faces, mut problems) = read(ThemeMode::Dark);
      let (light, _, more) = read(ThemeMode::Light);
      problems.extend(more);
      problems.sort_by(|a, b| (a.text, a.line, &a.why).cmp(&(b.text, b.line, &b.why)));
      problems.dedup();
      Self {
         dark,
         light,
         faces,
         problems,
      }
   }

   #[must_use]
   pub const fn get(&self, mode: ThemeMode) -> &Sheet {
      match mode {
         ThemeMode::Dark => &self.dark,
         ThemeMode::Light => &self.light,
      }
   }

   #[must_use]
   pub const fn is_empty(&self) -> bool {
      self.dark.rules.is_empty()
         && self.light.rules.is_empty()
         && self.faces.is_empty()
   }
}

/// Reads statements into one mode's sheet, the at-rules of both, and what
/// it leaves out.
struct Reader<'a> {
   vars:     Vars<'a>,
   mode:     ThemeMode,
   /// The number of the text being read, and its lines.
   text:     usize,
   lines:    Lines,
   rules:    Vec<Rule>,
   /// The rules of what is `!important`, which apply after all the others.
   important: Vec<Rule>,
   /// Whether the block being read is for dark mode only.
   within_dark: bool,
   /// The web surfaces the rules for dark mode have styled.
   darkened: Vec<Darkened>,
   /// The rules with those a color will derive.
   count:    usize,
   props:    usize,
   faces:    Vec<Face>,
   problems: Vec<Problem>,
}

/// A web surface a rule for dark mode has styled.
#[derive(PartialEq, Eq)]
struct Darkened {
   select: &'static str,
   hover:  &'static str,
   when:   When,
}

/// One selector of a list, whether it says `:hover`, and the element it names.
fn written(text: &str) -> Result<(&str, Block, Selector), String> {
   let (text, block) =
      text.strip_suffix(":hover").map_or((text, Block::Set), |text| (text, Block::Hover));
   if text.contains(":hover") {
      return Err(format!("{text:?}: :hover goes at the very end"));
   }
   let selector = Selector::parse(text)?;
   let last = selector.last();
   let named = last.target == Target::Div && (last.pattern().is_some() || last.tests.id);
   if block == Block::Hover && !named {
      return Err(format!("{text:?}: :hover goes on a container with an ID"));
   }
   Ok((text, block, selector))
}

impl Reader<'_> {
   fn read_text(&mut self, css: &str) {
      let (text, unclosed) = blank_comments(css);
      self.lines = Lines::of(&text);
      if let Some(at) = unclosed {
         self.problem(at, "a comment that is never closed runs to the end of the file");
      }
      self.read(&text, 0, 0);
   }

   fn problem(&mut self, at: usize, why: impl Into<String>) {
      if self.problems.len() < Sheet::MOST_PROBLEMS {
         self.problems.push(Problem {
            text: self.text,
            line: self.lines.at(at),
            why:  why.into(),
         });
      }
   }

   /// The statements of `text`, at byte `base`, inside `depth` blocks of a
   /// mode (`.theme-dark`, `@media (prefers-color-scheme: dark)`).
   fn read(&mut self, text: &str, base: usize, depth: usize) {
      let (found, unclosed) = statements(text, base);
      if let Some(at) = unclosed {
         self.problem(at, "a block that is never closed runs to the end of the file");
      }
      for statement in found {
         if let Err(why) = self.statement(&statement, depth) {
            self.problem(statement.at, why);
         }
      }
   }

   fn statement(&mut self, statement: &Statement<'_>, depth: usize) -> Result<(), String> {
      let &Statement { head, at, body } = statement;
      let word = head
         .split_once(|c: char| c.is_whitespace() || c == '(')
         .map_or(head, |(word, _)| word)
         .to_ascii_lowercase();
      let scoped = depth > 0;
      let scope = match word.as_str() {
         "@media" => classify_media(head),
         _ if word.starts_with('@') => None,
         _ => global_scope(head),
      };
      match (word.as_str(), body, scope) {
         (_, Some((body, base)), Some(scope)) => {
            if depth == MAX_MEDIA_DEPTH {
               return Err(format!(
                  "blocks of a mode are not read more than {MAX_MEDIA_DEPTH} deep"
               ));
            }
            if scope.includes(self.mode) {
               let outside = self.within_dark;
               self.within_dark |= scope == Scope::Dark;
               self.read(body, base, depth + 1);
               self.within_dark = outside;
            }
            Ok(())
         },
         ("@media", ..) => Err("@media is read for prefers-color-scheme only".to_owned()),
         ("@charset", None, _) | ("@shader", Some(_), _) => Ok(()),
         ("@font-face", Some((body, base)), _) if !scoped => self.face(body, base, at),
         ("@import", ..) => Err("a theme is one file: @import is not read".to_owned()),
         _ if word.starts_with('@') && scoped => Err(format!("{word} is not read inside a mode")),
         _ if word.starts_with('@') => Err(format!("{word} is not read")),
         (_, Some((body, base)), None) => self.rules(statement, body, base),
         (_, None, _) if head.starts_with("--") => Ok(()),
         (_, None, _)
            if scoped
               && head.split_once(':').is_some_and(|(name, value)| may_be_page_picture(name, value)) =>
         {
            Ok(())
         },
         (_, None, _) if scoped => {
            Err(format!("{head:?}: a block of a mode holds variables and rules"))
         },
         (_, None, _) => Err(format!("{head:?} is neither a rule nor an at-rule")),
      }
   }

   /// An `@font-face`. A descriptor that cannot be read is left out alone.
   fn face(&mut self, body: &str, base: usize, at: usize) -> Result<(), String> {
      let (mut family, mut src) = (None, None);
      for Said { at, said } in declarations(body, base) {
         let read = said.and_then(|(name, value)| {
            let inside = |function: &str| {
               let named = value.get(..function.len())?.eq_ignore_ascii_case(function);
               let inside = value[function.len()..].strip_prefix('(')?.strip_suffix(')');
               inside.filter(|_| named).and_then(quoted).map(str::to_owned)
            };
            match name.to_ascii_lowercase().as_str() {
               "font-family" => family = Some(quoted(value).unwrap_or(value).to_owned()),
               "src" => {
                  let read = inside("url").map(Src::Url).or_else(|| inside("local").map(Src::Local));
                  src = Some(read.ok_or("src is one url(\"file\") or local(\"family\"), quoted")?);
               },
               _ => {
                  return Err(format!(
                     "{name} is not read in @font-face: the font's own weights and styles are used"
                  ));
               },
            }
            Ok(())
         });
         if let Err(why) = read {
            self.problem(at, why);
         }
      }
      let (Some(family), Some(src)) = (family, src) else {
         return Err("@font-face names a font-family and its src".to_owned());
      };
      self.faces.push(Face {
         family,
         src,
         line: self.lines.at(at),
      });
      Ok(())
   }

   /// The rules of a list: of the elements it names, and of those its web
   /// classes stand for. A theme for the web lists classes nothing here stands
   /// for next to those, so there each is left out by itself. The others share
   /// one block, as in any list.
   fn rules(&mut self, list: &Statement<'_>, body: &str, base: usize) -> Result<(), String> {
      let found = crate::read::list(list.head)
         .map(|text| {
            let (select, hover) =
               text.strip_suffix(":hover").map_or((text, ""), |select| (select, ":hover"));
            (text, Surface::read(select), hover)
         })
         .collect::<Vec<_>>();
      if found.iter().all(|(_, surface, _)| surface.is_none()) {
         return self.rule(list.head, body, base, None);
      }
      let mut named = Vec::new();
      let mut others = Vec::new();
      for (text, surface, hover) in found {
         match surface {
            Some(surface) => {
               if !named.contains(&(surface, hover)) {
                  named.push((surface, hover));
               }
            },
            None => match written(text) {
               Ok(_) => others.push(text),
               Err(why) => self.problem(list.at, why),
            },
         }
      }
      for (surface, hover) in named {
         if !self.applies(surface, hover) {
            continue;
         }
         let select = format!("{}{hover}", surface.select);
         let before = self.props;
         if let Err(why) = self.rule(&select, body, base, Some(surface)) {
            self.problem(list.at, why);
         }
         if self.props > before {
            self.styled(surface, hover);
         }
      }
      if others.is_empty() {
         return Ok(());
      }
      self.rule(&others.join(", "), body, base, None)
   }

   /// Whether a rule for `surface` applies in this mode. As with variables, a
   /// darker or midnight variant only fills in where neither a rule for dark
   /// mode nor the other variant was: the client has a single dark mode.
   fn applies(&self, surface: Surface, hover: &str) -> bool {
      match surface.when {
         When::Always => true,
         When::Light => self.mode == ThemeMode::Light,
         When::Dark => self.mode == ThemeMode::Dark,
         When::Darker | When::Midnight => {
            self.mode == ThemeMode::Dark
               && self
                  .darkened
                  .iter()
                  .filter(|known| known.select == surface.select && known.hover == hover)
                  .all(|known| known.when == surface.when)
         },
      }
   }

   /// Notes that a rule styled `surface`, if it was for dark mode only.
   fn styled(&mut self, surface: Surface, hover: &'static str) {
      let when = match surface.when {
         When::Always if self.within_dark => When::Dark,
         When::Always | When::Light => return,
         when => when,
      };
      let styled = Darkened {
         select: surface.select,
         hover,
         when,
      };
      if !self.darkened.contains(&styled) {
         self.darkened.push(styled);
      }
   }

   /// One rule per selector of the list, sharing the block's properties. A
   /// list one of whose selectors cannot be read is left out whole, and a
   /// declaration that does nothing on one of them is reported once.
   /// Of a web `surface`'s rule only the look is taken.
   fn rule(
      &mut self,
      head: &str,
      body: &str,
      base: usize,
      surface: Option<Surface>,
   ) -> Result<(), String> {
      let mut written = Vec::new();
      for text in list(head) {
         if self.count + written.len() == Sheet::MOST {
            return Err(Sheet::over());
         }
         written.push(self::written(text)?);
      }
      let mut read = Vec::new();
      for Said { at, said } in declarations(body, base) {
         if surface.is_some() && matches!(said, Ok((name, _)) if !Surface::styles(name)) {
            continue;
         }
         match said.and_then(|(name, value)| self.declaration(name, value).map(|said| (name, said))) {
            Ok((_, (_, said)))
               if surface.is_some_and(|surface| !said.iter().all(|prop| surface.takes(prop))) => {},
            Ok((name, (important, said))) => read.push((at, important, (name, said))),
            Err(why) => self.problem(at, why),
         }
      }
      // Nothing of its look is left.
      if surface.is_some() && read.is_empty() && !body.trim().is_empty() {
         return Ok(());
      }
      let mut kinds = Vec::new();
      for (text, block, selector) in &written {
         let kind = (selector.target(), *block);
         if !kinds.iter().any(|&(known, _)| known == kind) {
            kinds.push((kind, *text));
         }
      }
      for (at, _, (name, said)) in &read {
         let refused = kinds.iter().find(|((target, block), _)| {
            !said.iter().all(|prop| accepts(*target, *block, prop))
         });
         if let Some(((target, block), text)) = refused {
            let hover = if *block == Block::Hover { ":hover" } else { "" };
            let word = target.word();
            self.problem(*at, format!("{text}{hover}: {name} does nothing on {word}{hover}"));
         }
      }
      let cover = surface.and_then(Surface::cover).filter(|_| {
         let mut said = read.iter().flat_map(|(.., (_, said))| said);
         said.any(|prop| matches!(prop, Prop::Background(_)))
      });
      let (important, plain) = read
         .into_iter()
         .map(|(_, important, (_, said))| (important, said))
         .partition::<Vec<_>, _>(|&(important, _)| important);
      if !plain.is_empty() || important.is_empty() {
         self.take(&written, &kinds, &plain)?;
      }
      if !important.is_empty() {
         let before = self.rules.len();
         self.take(&written, &kinds, &important)?;
         self.important.extend(self.rules.drain(before..));
      }
      cover.map_or(Ok(()), |cover| self.rule(cover, "background: transparent", base, None))
   }

   /// Adds a rule for each selector `written`, sharing what of `read` its
   /// kind takes.
   fn take(
      &mut self,
      written: &[(&str, Block, Selector)],
      kinds: &[((Target, Block), &str)],
      read: &[(bool, Vec<Prop>)],
   ) -> Result<(), String> {
      let blocks = kinds
         .iter()
         .map(|&((target, block), _)| {
            read
               .iter()
               .filter(|(_, said)| said.iter().all(|prop| accepts(target, block, prop)))
               .flat_map(|(_, said)| said.iter().cloned())
               .collect::<Arc<[Prop]>>()
         })
         .collect::<Vec<_>>();
      let props = blocks.iter().map(|props| props.len()).sum::<usize>();
      let colored = blocks
         .iter()
         .map(|props| props.iter().any(|prop| matches!(prop, Prop::TextColor(_))))
         .collect::<Vec<_>>();
      let mut count = 0;
      let mut sharing = Vec::new();
      for (_, block, selector) in written {
         let kind = (selector.target(), *block);
         let at = kinds.iter().position(|&(known, _)| known == kind).unwrap_or_default();
         let derives = matches!(kind, (Target::Div | Target::Svg, Block::Set)) && colored[at];
         count += 1 + usize::from(derives);
         sharing.push(at);
      }
      if self.count + count > Sheet::MOST {
         return Err(Sheet::over());
      }
      if self.props + props > Sheet::MOST_PROPS {
         return Err(format!("a sheet holds at most {} properties", Sheet::MOST_PROPS));
      }
      self.count += count;
      self.props += props;
      for ((_, block, selector), at) in written.iter().zip(sharing) {
         self.rules.push(Rule::new(selector.clone(), *block, blocks[at].clone()));
      }
      Ok(())
   }

   /// The properties of a declaration, and whether it is `!important`.
   fn declaration(&mut self, name: &str, value: &str) -> Result<(bool, Vec<Prop>), String> {
      if name.starts_with("--") {
         return Err("a variable goes in :root".to_owned());
      }
      let value = self.vars.expand(value)?;
      let bare = strip_important(&value);
      let props = declaration(&name.to_ascii_lowercase(), bare)?;
      Ok((bare != value.trim(), props))
   }
}

#[cfg(test)]
mod tests {
   use std::slice;

   use super::*;
   use crate::{
      ThemeSpec,
      color::Color,
      elements::{
         props::{
            Axis,
            Len,
            Sizes,
         },
         selector::Level,
      },
   };

   fn read(css: &str) -> Elements {
      ThemeSpec::parse_css(&format!(":root {{ --accent: #46aec5; }}\n{css}")).elements()
   }

   /// The selectors of `sheet`'s rules, written as `texts`.
   fn ends(sheet: &Sheet, texts: &[&str]) {
      let want = texts.iter().map(|text| Selector::parse(text).expect(text)).collect::<Vec<_>>();
      let found = sheet.rules.iter().map(|rule| rule.selector.clone()).collect::<Vec<_>>();
      assert_eq!(found, want, "{texts:?}");
   }

   #[test]
   fn a_theme_file_holds_tokens_and_element_rules_and_each_reader_takes_its_own() {
      let found = read(
         "/* @name x */\n.theme-dark { --x: #fff; }\n@media (prefers-color-scheme: dark) { :root \
          { --y: #000; } }\n#nav, #panels { background: var(--accent); content: \"}\"; border: \
          1px solid var(--none, #333); }\n#nav:hover { border-color: #fff; }\n@shader \
          background { fn f() {} }",
      );
      assert_eq!(found.problems.len(), 1, "content, once for the list: {found:?}");
      let rules = &found.dark.rules;
      ends(&found.dark, &["#nav", "#panels", "#nav"]);
      assert_eq!(rules[0].props[0], Prop::Background(Color::rgb(0x46, 0xAE, 0xC5)));
      assert!(rules[0].props.contains(&Prop::BorderColor(Color::rgb(0x33, 0x33, 0x33))));
      assert_eq!(rules[2].block, Block::Hover);
   }

   #[test]
   fn a_web_class_gives_its_element_the_look_and_not_the_layout() {
      let found = read(
         ".sidebar_a1, #x { background: #101112; width: 10px; }\n.panels_a, .other_b { \
          border-radius: 4px; display: none; }\n.theme-light .chat_c { background: #fff; \
          }\n.visual-refresh { .member_d:hover { background: #333; } }\n.membersWrap_e { \
          background: #222; }\n.members_e { background: transparent; }",
      );
      ends(&found.dark, &["#sidebar-nav", "#x", "#user-panels", "#member", "#member-list-aside"]);
      let rules = &found.dark.rules;
      assert_eq!(rules[0].props.len(), 1, "no width");
      assert!(rules[1].props.len() > 1, "an ID keeps its layout");
      assert!(!rules[2].props.contains(&Prop::Hidden));
      assert_eq!(rules[3].block, Block::Hover);
      assert_eq!(rules[4].props[0], Prop::Background(Color::rgb(0x22, 0x22, 0x22)));
      assert_eq!(found.light.rules.len(), 6);
      assert_eq!(found.problems.len(), 1, "the class nothing stands for: {found:?}");
      assert_eq!(found.problems[0].line, 3);
   }

   #[test]
   fn the_fill_in_the_message_box_lets_a_web_background_through() {
      let message_box = "#composer-area > div:not([id]):not(:nth-child(3))";
      let found = read(".channelTextArea_a { background: #123456; }");
      ends(&found.dark, &[message_box, &format!("{message_box} > div:nth-child(2)")]);
      assert_eq!(found.dark.rules[1].props[0], Prop::Background(Color::TRANSPARENT));
      let found = read(".channelTextArea_a { border-radius: 4px; }");
      ends(&found.dark, &[message_box]);
   }

   #[test]
   fn a_darker_variant_fills_in_for_a_web_class_in_dark_mode() {
      let backgrounds = |css: &str| {
         let found = read(css);
         assert_eq!(found.light.rules.len(), 0, "{css}");
         let props = found.dark.rules.iter().flat_map(|rule| rule.props.iter());
         props.cloned().collect::<Vec<_>>()
      };
      let one = Prop::Background(Color::rgb(0x11, 0x11, 0x11));
      let two = Prop::Background(Color::rgb(0x22, 0x22, 0x22));
      let darker = ".theme-darker .sidebar_a { background: #111; }";
      let midnight = ".theme-midnight .sidebar_a { background: #222; }";
      let dark = ".theme-dark .sidebar_a { background: #222; }";
      assert_eq!(backgrounds(darker), slice::from_ref(&one));
      assert_eq!(backgrounds(&format!("{darker}{midnight}")), slice::from_ref(&one));
      assert_eq!(backgrounds(&format!("{dark}{darker}")), slice::from_ref(&two));
      let nested = ".theme-dark { .sidebar_a { background: #222; } }";
      assert_eq!(backgrounds(&format!("{nested}{darker}")), slice::from_ref(&two));
      let listed = ".theme-darker .sidebar_a, .theme-midnight .sidebar_a { background: #111; }";
      assert_eq!(backgrounds(listed), slice::from_ref(&one));
      let layout = ".theme-dark .sidebar_a { display: grid; }";
      assert_eq!(backgrounds(&format!("{layout}{darker}")), slice::from_ref(&one));
      let again = ".theme-darker .sidebar_a { background: #222; }";
      let both = [one, two];
      assert_eq!(backgrounds(&format!("{darker}{again}")), both, "every rule of the variant");
      assert_eq!(backgrounds(&format!("{darker}{dark}")), both, "the last one applies");
   }

   #[test]
   fn a_list_that_names_dark_mode_counts_as_a_rule_for_it() {
      let found = read(
         ".sidebar_a, .theme-dark .sidebar_a { background: #222; }
          .theme-darker .sidebar_a { background: #111; }",
      );
      let two = Prop::Background(Color::rgb(0x22, 0x22, 0x22));
      let mut props = found.dark.rules.iter().flat_map(|rule| rule.props.iter());
      assert!(props.all(|prop| *prop == two));
   }

   #[test]
   fn an_inner_box_in_a_list_leaves_the_outer_one() {
      let found = read(".chatContent_a, .chat_a { background: transparent; }");
      assert_eq!(found.dark.rules.len(), 1);
   }

   #[test]
   fn a_web_class_says_nothing_about_layout_it_leaves_out() {
      let found = read(".sidebar_a { background: #123456; display: grid; mask: none; gap: 1ch; }");
      assert_eq!(found.problems.len(), 0, "{:?}", found.problems);
      assert_eq!(found.dark.rules[0].props[..], [Prop::Background(Color::rgb(0x12, 0x34, 0x56))]);
      let found = read(".sidebar_a { background: nonsense; }");
      assert_eq!(found.problems.len(), 1, "{:?}", found.problems);
   }

   #[test]
   fn a_web_class_in_a_long_list_leaves_the_block_shared() {
      let others = (0..200).map(|n| format!("#x{n}")).collect::<Vec<_>>().join(", ");
      let block = "background: #123456; ".repeat(500);
      let found = read(&format!(".sidebar_a, .sidebar_b, {others} {{ {block} }}"));
      assert_eq!(found.problems.len(), 0, "{:?}", found.problems);
      assert_eq!(found.dark.rules.len(), 201);
   }

   #[test]
   fn every_surface_is_a_selector() {
      let doc = include_str!("../../../../docs/element-rules.md");
      for web::Named { word, select, .. } in web::SURFACES {
         assert!(Selector::parse(select).is_ok(), "{word}: {select}");
         let class = format!("`{word}_`");
         let row = doc.lines().find(|line| line.starts_with('|') && line.contains(&class));
         assert!(row.is_some_and(|row| row.contains(&format!("| `{select}` |"))), "{class}: {row:?}");
      }
   }

   #[test]
   fn a_mistake_leaves_out_only_itself_and_names_its_line() {
      let found = read(
         "#a { gap: 4px;\n  colour: red;\n  width: 10px; }\n.b, #c { gap: 1px; }\n@layer x { }\n#d \
          { background: var(--missing); }\n#e::text { padding: 1px; }\n#f { gap: 1px",
      );
      let lines = found
         .problems
         .iter()
         .map(|problem| problem.line - 1)
         .collect::<Vec<_>>();
      assert_eq!(lines, [2, 4, 5, 6, 7, 8], "{:?}", found.problems);
      ends(&found.dark, &["#a", "#d", "#e::text", "#f"]);
      assert_eq!(found.dark.rules[0].props.len(), 2, "gap and width stay");
      assert_eq!(read("#a { }\n/* open").problems[0].line, 3);
      assert_eq!(read("#a, #b, #c { colour: red; }").problems.len(), 1, "once for the list");
      let hovered = read(
         "#x svg:hover { color: #fff; }\n#x > div:hover { gap: 1px; }\ndiv[id]:hover, #x:hover { \
          gap: 1px; }",
      );
      let lines = hovered.problems.iter().map(|problem| problem.line).collect::<Vec<_>>();
      assert_eq!(lines, [2, 3], "{:?}", hovered.problems);
      let scoped = read(
         "* { gap: 1px; }\nbody { --x: 1px; background: url(https://a.b/c.png); #a { gap: 1px; } }",
      );
      assert_eq!(scoped.problems.len(), 1, "the picture is the wallpaper's: {:?}", scoped.problems);
      ends(&scoped.dark, &["#a"]);
   }

   #[test]
   fn what_is_important_applies_after_every_other_rule() {
      let found = read(
         "#a { gap: 1px !important; gap: 2px; width: 1px; }\n#b { color: #fff ! IMPORTANT; }\n#a { \
          gap: 3px; }",
      );
      assert!(found.problems.is_empty(), "{:?}", found.problems);
      ends(&found.dark, &["#a", "#a", "#a", "#b", "#b::text"]);
      let props = |at: usize| found.dark.rules[at].props.to_vec();
      assert_eq!(props(0), [Prop::Gap(Len::Px(2.0)), Prop::Size(Sizes::Size, Axis::Width, Len::Px(1.0))]);
      assert_eq!(props(1), [Prop::Gap(Len::Px(3.0))]);
      assert_eq!(props(2), [Prop::Gap(Len::Px(1.0))]);
   }

   #[test]
   fn an_escaped_brace_is_part_of_an_id() {
      let found = read("#a #\\{\\} { gap: 1px; }\n#b { gap: 1px; }\n#\\7B { gap: 1px; }");
      assert_eq!(found.problems.len(), 1, "the hex escape: {:?}", found.problems);
      ends(&found.dark, &["#a #\\{\\}", "#b"]);
      let level = |name: &'static [u8]| Level { name, ..Level::EMPTY };
      assert!(found.dark.rules[0].selector.matches(&[level(b"a"), level(b"{}")]));
   }

   #[test]
   fn a_selector_ending_in_a_backslash_is_a_problem() {
      for css in ["#a\\ { gap: 1px; }", "#a\\\n{ gap: 1px; }", "#\\* { gap: 1px; }"] {
         let found = read(css);
         assert!(found.dark.rules.is_empty(), "{css:?}");
         assert_eq!(found.problems.len(), 1, "{css:?}: {:?}", found.problems);
      }
   }

   /// `var()` is read as the token reader reads it, within its bounds.
   #[test]
   fn var_is_expanded_within_the_token_readers_bounds() {
      let deep = format!("{}#fff{}", "var(--n, ".repeat(200_000), ")".repeat(200_000));
      let long = "var(--b) ".repeat(20_000);
      let root = format!(":root {{ --b: {}; }}", "x".repeat(16_000));
      for (value, why) in [
         (deep.as_str(), "deep"),
         (long.as_str(), "16 KB"),
         ("VAR(--accent)", ""),
      ] {
         let found = read(&format!("{root}\n#a {{ background: {value}; }}"));
         let problems = found.problems.iter().map(|p| p.why.as_str()).collect::<Vec<_>>();
         match why {
            "" => assert_eq!(problems, Vec::<&str>::new()),
            _ => assert!(problems.iter().any(|p| p.contains(why)), "{why}: {problems:?}"),
         }
      }
   }

   #[test]
   fn quoted_text_holds_what_css_would_quote() {
      let found = read(
         "#a::after { content: \"it's!\"; }\n#b::after { content: '}'; }\n@font-face { \
          font-family: 'a\"b'; src: local( \"x;y\" ); }",
      );
      assert_eq!(found.problems, []);
      let content = |rule: &Rule| rule.props[0].clone();
      assert_eq!(content(&found.dark.rules[0]), Prop::Content("it's!".to_owned()));
      assert_eq!(content(&found.dark.rules[1]), Prop::Content("}".to_owned()));
      assert_eq!(found.faces, [Face {
         family: "a\"b".to_owned(),
         src:    Src::Local("x;y".to_owned()),
         line:   4,
      }]);
   }

   /// A descriptor that cannot be read is left out, not the face; a face
   /// without its src is.
   #[test]
   fn a_bad_descriptor_leaves_out_only_itself() {
      let found = read(
         "@font-face { font-family: \"gg sans\"; src: url(\"f.ttf\"); font-weight: 700; }\n\
          @font-face { font-family: \"x\"; src: f.ttf; }",
      );
      assert_eq!(found.faces.len(), 1);
      let lines = found.problems.iter().map(|problem| problem.line).collect::<Vec<_>>();
      assert_eq!(lines, [2, 3, 3], "{:?}", found.problems);
   }

   /// Element rules follow the token reader's blocks of a mode, with that
   /// mode's variables; what it skips is reported once.
   #[test]
   fn rules_inside_a_mode_apply_in_that_mode() {
      let elements = ThemeSpec::parse_css(
         ":root { --bg: #000; #root { opacity: 0.5; } }\n.theme-light { --bg: #fff; #light { \
          background: var(--bg); } }\n@media (prefers-color-scheme: dark) { #dark { gap: 1px; } \
          .theme-light { #never { gap: 1px; } } }\n#both { background: var(--bg); }\n@media \
          (min-width: 10px) { #wide { gap: 1px; } }\n.theme-dark { @font-face { font-family: \
          \"x\"; src: local(\"y\"); } }",
      )
      .elements();
      ends(&elements.dark, &["#root", "#dark", "#both"]);
      ends(&elements.light, &["#root", "#light", "#both"]);
      let first = |sheet: &Sheet, rule: usize| sheet.rules[rule].props[0].clone();
      assert_eq!(first(&elements.dark, 2), Prop::Background(Color::rgb(0, 0, 0)));
      assert_eq!(first(&elements.light, 2), Prop::Background(Color::WHITE));
      assert_eq!(first(&elements.light, 1), Prop::Background(Color::WHITE));
      let problems = &elements.problems;
      assert_eq!(problems.len(), 2, "{problems:?}");
      assert!(problems[0].why.contains("prefers-color-scheme"));
      assert!(problems[1].why.contains("inside a mode"));
   }

   /// Quick CSS reads on after the theme, as one sheet: its variables win
   /// in the theme's rules, the theme's are its own too, its rules come last,
   /// and each keeps its own problems.
   #[test]
   fn quick_css_reads_on_after_the_theme() {
      let theme = ThemeSpec::parse_css(":root { --panel: #111; } #a { background: var(--panel); }");
      let quick = ThemeSpec::parse_css(
         ":root { --panel: #222; }\n#b { background: var(--panel); }\n#a { gap: 1px; colour: \
          red; }",
      );
      let merged = theme.merge(&quick).with_picked(crate::Picked::new());
      let both = merged.elements();
      assert_eq!(both.problems, [Problem {
         text: 1,
         line: 3,
         why:  "unknown property \"colour\"".to_owned(),
      }]);
      ends(&both.dark, &["#a", "#b", "#a"]);
      let panel = Prop::Background(Color::rgb(0x22, 0x22, 0x22));
      assert_eq!(both.dark.rules[0].props, both.dark.rules[1].props);
      assert_eq!(*both.dark.rules[1].props, [panel]);
   }

   /// Both readers skip what is nested where it cannot be, and what follows
   /// it stays.
   #[test]
   fn a_nested_block_is_skipped_whole() {
      let spec = ThemeSpec::parse_css(
         ".theme-light { --a: #111; #nav { --b: #222; gap: 1px; } --c: #333; }\n#a { gap: 1px; #b \
          { gap: 2px; opacity: 0; } opacity: 1; }",
      );
      assert_eq!(spec.light.keys().collect::<Vec<_>>(), ["--a", "--c"]);
      assert_eq!(*spec.elements().dark.rules[0].props, [
         Prop::Gap(Len::Px(1.0)),
         Prop::Opacity(1.0)
      ]);
   }

   /// What both readers read after `css`: a token and a rule.
   fn read_after(css: &str) -> (bool, usize) {
      let spec = ThemeSpec::parse_css(&format!("{css}\n:root {{ --last: #fff; }}\n#last {{ }}"));
      let last = Selector::parse("#last").expect("selector");
      let rules = &spec.elements().dark.rules;
      (
         spec.root.contains_key("--last"),
         rules.iter().filter(|rule| rule.selector == last).count(),
      )
   }

   /// A comment starts neither in a string nor in an address, a shader's line
   /// comments hold anything, and what does not close on its line spoils only
   /// itself.
   #[test]
   fn a_comment_string_or_address_spoils_only_itself() {
      let shaders = ["don't", "if (x) {", "}", ":(", "/*", "\""]
         .map(|comment| format!("@shader background {{\n // {comment}\n fn f() {{ }}\n}}"));
      let written = [
         "#a::after { content: \"/*\"; }",
         "@font-face { font-family: \"x\"; src: url(\"x/*.ttf\"); }",
         ":root { --image: url(x/*.png); }",
         ":root { --a: 'x\ny'; --b: blue; }",
         ":root { --a: url(x; --b: blue; }",
         "#a::after { content: \"unclosed; }",
      ];
      for css in written.map(str::to_owned).into_iter().chain(shaders) {
         assert_eq!(read_after(&css), (true, 1), "{css}");
      }
   }

   /// Each start that closes nowhere looks no further than the first did, so a
   /// file of them takes no longer than any other.
   #[test]
   fn what_never_closes_is_looked_for_once() {
      for open in ["url(", "\"\\", "'\\"] {
         let css = open.repeat((1 << 16) / open.len());
         let started = std::time::Instant::now();
         assert_eq!(ThemeSpec::parse_css(&css).elements().dark.rules, []);
         assert!(started.elapsed().as_secs() < 5, "{open}: {:?}", started.elapsed());
      }
   }

   #[test]
   fn var_takes_the_fallback_of_a_variable_without_a_value() {
      let vars = ":root { --self: var(--self, #111); --a: var(--b); --b: var(--a); --lost: \
                  var(--none); --far: var(--lost, #fff); }";
      for var in ["--none", "--self", "--a", "--b", "--lost", "--far"] {
         let found = read(&format!("{vars}\n#a {{ background: var({var}, #fff); }}"));
         assert_eq!(found.problems, [], "{var}");
         assert_eq!(*found.dark.rules[0].props, [Prop::Background(Color::WHITE)], "{var}");
      }
   }

   /// How deep a variable is counted from where it is read, so one too deep
   /// under another is read whole on its own.
   #[test]
   fn a_variable_too_deep_under_another_is_read_on_its_own() {
      let chain = (0..16).map(|n| format!("--v{n}: var(--v{});", n + 1)).collect::<Vec<_>>();
      let chain = chain.join(" ");
      let found = read(&format!(
         ":root {{ {chain} --v16: #fff; }}\n#a {{ background: var(--v0); }}\n#b {{ background: \
          var(--v8); }}"
      ));
      let problems = found.problems.iter().map(|p| (p.line, p.why.as_str())).collect::<Vec<_>>();
      assert_eq!(problems, [(3, "var() is not read more than 16 deep")]);
      assert_eq!(*found.dark.rules[1].props, [Prop::Background(Color::WHITE)]);
   }

   #[test]
   fn property_and_at_rule_names_are_read_in_any_case() {
      let found = read(
         "@Font-Face { Font-Family: \"x\"; SRC: local(\"y\"); }\n@MEDIA(prefers-color-scheme: \
          dark) { #a { GAP: 1px; } }",
      );
      assert_eq!(found.problems, []);
      assert_eq!(found.faces.len(), 1);
      assert_eq!(*found.dark.rules[0].props, [Prop::Gap(Len::Px(1.0))]);
      let face = read("@font-face { font-family: \"a,b\"; src: URL(\"a.ttf\"); }");
      assert_eq!(face.faces[0].src, Src::Url("a.ttf".to_owned()));
      let family = read("#a::after { font-family: \"a,b\", serif; }");
      assert_eq!(*family.dark.rules[0].props, [Prop::FontFamily("a,b".to_owned())]);
   }

   #[test]
   fn what_is_over_a_cap_is_left_out_alone() {
      let long = "x".repeat(2000);
      let full = "#a, ".repeat(Sheet::MOST - 1);
      let found = read(&format!(
         "#{long} {{ }}\n{full}#a {{ }}\n#over {{ }}\n.no {{ }}"
      ));
      let lines = found
         .problems
         .iter()
         .map(|problem| problem.line)
         .collect::<Vec<_>>();
      assert_eq!(lines, [2, 4, 5], "{:?}", found.problems);
      assert_eq!(found.dark.rules.len(), Sheet::MOST);
      let colored = "#a, ".repeat(Sheet::MOST / 2 - 1);
      let derived = read(&format!("{colored}#a {{ color: #fff; }}\n#b {{ color: #fff; }}"));
      let lines = derived.problems.iter().map(|problem| problem.line).collect::<Vec<_>>();
      assert_eq!(lines, [3], "the colors' rules count: {:?}", derived.problems);
      assert_eq!(derived.dark.rules.len(), Sheet::MOST);
   }

   /// A list's selectors share its properties, and a declaration one of them
   /// refuses is reported once, so a long list of a long block costs no more
   /// than the two.
   #[test]
   fn a_list_reads_its_block_once() {
      let list = "#a::text, ".repeat(2000);
      let block = "gap: 1px;\ncolor: #fff;\n".repeat(500);
      let found = read(&format!("{list}#b {{ {block} }}"));
      assert_eq!(found.problems.len(), Sheet::MOST_PROBLEMS);
      let rules = &found.dark.rules;
      assert!(Arc::ptr_eq(&rules[0].props, &rules[1999].props));
      assert_eq!(rules[0].props.len(), 500);
      let refused = read("#a::text, #b::text, #c { gap: 1px; }\n#d:not(#e, #f) { }");
      let why = refused.problems.iter().map(|p| (p.line, p.why.as_str())).collect::<Vec<_>>();
      assert_eq!(why, [
         (2, "#a::text: gap does nothing on ::text"),
         (3, "\"#d:not(#e, #f)\": `:not(a, b)` is written `:not(a):not(b)`"),
      ]);
   }

   /// A rule reads a `@param` as a token does, with what is picked for it.
   #[test]
   fn reads_params_with_what_is_picked() {
      let theme = ThemeSpec::parse_css(
         "/* @param ink color #ff0000 */\n#a { background: var(--param-ink); }",
      );
      assert!(theme.reads_params());
      let ink = |spec: &ThemeSpec| spec.elements().dark.rules[0].props[0].clone();
      assert_eq!(ink(&theme), Prop::Background(Color::rgb(0xFF, 0, 0)));
      let picked = theme.with_picked(crate::Picked::from([(
         "ink".to_owned(),
         serde_json::json!("#00ff00"),
      )]));
      assert_eq!(ink(&picked), Prop::Background(Color::rgb(0, 0xFF, 0)));
   }

   /// `docs/element-rules.md` against the reader: each example in its
   /// tables is read as the table says, a selector with an empty block, a
   /// declaration in a rule or an added rectangle, an at-rule as it stands.
   #[test]
   fn every_example_of_the_reference_is_read_as_it_says() {
      let parse = |css: &str| ThemeSpec::parse_css(css).elements();
      let reads = |css: &str| parse(css).problems.is_empty();
      let doc = include_str!("../../../../docs/element-rules.md");
      let mut section = "";
      let mut checked = 0;
      for line in doc.lines() {
         if let Some(title) = line.strip_prefix("## ") {
            section = title;
            continue;
         }
         let cells = line.split(" | ").collect::<Vec<_>>();
         let (Some(examples), Some(&read)) = (cells.first(), cells.get(1)) else {
            continue;
         };
         let want = match read {
            "yes" => true,
            "no" => false,
            _ => continue,
         };
         for example in examples.trim_start_matches("| ").split('`').skip(1).step_by(2) {
            let read = match section {
               "Selectors" => {
                  let elements = parse(&format!("{example} {{ }}"));
                  elements.problems.is_empty() && !elements.dark.rules.is_empty()
               },
               "Properties" => {
                  ["#x", "#x::after"]
                     .iter()
                     .any(|select| reads(&format!("{select} {{ {example}; }}")))
               },
               _ => reads(example),
            };
            assert_eq!(read, want, "{section}: {example}");
            checked += 1;
         }
      }
      assert!(checked > 60, "{checked} examples");
   }
}
