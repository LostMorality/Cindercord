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
mod parts;
pub mod props;
pub mod rules;
pub mod selector;
mod web;

use std::{
   collections::BTreeSet,
   fmt::{
      self,
      Write as _,
   },
   sync::Arc,
};

use crate::{
   ThemeSpec,
   color::{
      Color,
      parse_css_color,
   },
   css::{
      DarkLook,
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
      parts::{
         Part,
         SETTINGS_VARS,
         without_em,
      },
      props::{
         Block,
         Edges,
         Len,
         Prop,
         accepts,
         declaration,
         picture_position,
         quoted,
      },
      rules::{
         Index,
         Rule,
         with_derived,
      },
      selector::{
         Level,
         Selector,
         Target,
      },
      web::{
         Surface,
         When,
      },
   },
   images::{
      ImageTable,
      first_image,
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
   /// The background and the text color the rules give the element `name`,
   /// wherever it is.
   #[must_use]
   pub fn colors_of(&self, name: &str) -> (Option<Color>, Option<Color>) {
      let level = |name, target| {
         Level {
            name,
            target,
            container: false,
            ..Level::EMPTY
         }
      };
      let (mut fill, mut text) = (None, None);
      // What is written for the element itself, then for its painted box and
      // text, which go over it.
      for target in [Target::Div, Target::Box, Target::Text] {
         let path = [level(name.as_bytes(), Target::Div), level(&[], target)];
         let path = if target == Target::Div {
            &path[..1]
         } else {
            &path[..]
         };
         for rule in &self.rules {
            if rule.block != Block::Set || !rule.selector.matches(path) {
               continue;
            }
            for prop in rule.props.iter() {
               match (target, prop) {
                  (Target::Div | Target::Box, Prop::Background(color)) => fill = Some(*color),
                  (Target::Div | Target::Text, Prop::TextColor(color)) => text = Some(*color),
                  _ => {},
               }
            }
         }
      }
      (fill, text)
   }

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

impl Elements {
   /// The files `background-image` names, once each.
   #[must_use]
   pub fn images(&self) -> BTreeSet<&str> {
      [&self.dark, &self.light]
         .into_iter()
         .flat_map(|sheet| &sheet.rules)
         .flat_map(|rule| rule.props.iter())
         .filter_map(|prop| {
            match prop {
               Prop::BackgroundImage(file) => Some(file.as_str()),
               _ => None,
            }
         })
         .collect()
   }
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
   /// `url("fonts/x.ttf")`, relative to the theme file.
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
      let look = spec.dark_look();
      let read = |mode| {
         let vars = spec.vars(mode);
         let mut reader = Reader {
            vars: Vars::new(&vars, mode).in_look(look),
            images: &spec.images,
            mode,
            look,
            text: 0,
            lines: Lines::default(),
            rules: Vec::new(),
            important: Vec::new(),
            passed_on: [Vec::new(), Vec::new()],
            within_dark: false,
            darkened: Vec::new(),
            based: Vec::new(),
            count: 0,
            props: 0,
            faces: Vec::new(),
            problems: Vec::new(),
         };
         if let Some(shading) = shading(&mut reader.vars) {
            reader.read_text(&shading);
         }
         if let Some(brand) = brand(&mut reader.vars) {
            reader.read_text(&brand);
         }
         for (number, text) in texts.iter().enumerate() {
            reader.text = number;
            reader.read_text(text);
         }
         // Where the theme's own rules start.
         let own = if !reader.based.is_empty()
            && let Some(quiet) = like_the_web(&mut reader.vars)
         {
            let written = reader.rules.len();
            reader.read_text(&quiet);
            // Ahead of the theme's own, so those win.
            reader.rules.rotate_left(written);
            reader.rules.len() - written
         } else {
            0
         };
         let passed_on = reader.passed_on.into_iter().flatten();
         reader.rules.splice(own..own, passed_on);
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
   vars:        Vars<'a>,
   /// The pictures the theme carries.
   images:      &'a ImageTable,
   mode:        ThemeMode,
   /// Which dark look the rules for one apply in.
   look:        DarkLook,
   /// The number of the text being read, and its lines.
   text:        usize,
   lines:       Lines,
   rules:       Vec<Rule>,
   /// The rules of what is `!important`, which apply after all the others.
   important:   Vec<Rule>,
   /// The rules of what an element only passes on to those in it, the
   /// `!important` ones last: they apply ahead of all the others.
   passed_on:   [Vec<Rule>; 2],
   /// Whether the block being read is for dark mode only.
   within_dark: bool,
   /// The web surfaces the rules for dark mode have styled.
   darkened:    Vec<Darkened>,
   /// The web parts whose layout is among the rules.
   based:       Vec<&'static str>,
   /// The rules with those a color will derive.
   count:       usize,
   props:       usize,
   faces:       Vec<Face>,
   problems:    Vec<Problem>,
}

/// A web surface a rule for dark mode has styled.
#[derive(PartialEq, Eq)]
struct Darkened {
   select: &'static str,
   hover:  &'static str,
   when:   When,
}

/// The rules `ClearVision`'s `main.css` has for `--background-shading`, which
/// a theme built on it leaves to it: the whole window once, then each part
/// again with a share that `--background-shading-percent` scales. They are
/// read before the theme's own, so those win.
fn shading(vars: &mut Vars<'_>) -> Option<String> {
   /// The window's own share, over the shading itself.
   const WINDOW: f32 = 0.1;
   const PARTS: [(&str, f32); 9] = [
      ("#guild-header-row", 0.2),
      ("#channel-list-box", 0.2),
      ("#dm-list-box", 0.2),
      ("#channel-header", 0.5),
      ("#chat-pane", 0.4),
      ("#member-list-aside", 0.3),
      ("#user-panels", 0.5),
      ("#friends-tab-panel", 0.4),
      ("#friends-active-now", 0.2),
   ];
   let color = parse_css_color(&vars.expand("var(--background-shading)").ok()?)?;
   let percent = vars
      .expand("var(--background-shading-percent, 100%)")
      .ok()
      .and_then(|percent| percent.trim().strip_suffix('%')?.trim().parse::<f32>().ok())
      .filter(|percent| percent.is_finite())
      .map_or(1.0, |percent| percent / 100.0);
   let part = |select: &str, alpha: f32| {
      let alpha = alpha.clamp(0.0, 1.0);
      let Color { r, g, b, .. } = color;
      format!("{select} {{ background: rgba({r}, {g}, {b}, {alpha:.3}) }}")
   };
   let shown = (1.0 - f32::from(color.a) / 255.0) * WINDOW.mul_add(-percent, 1.0);
   let mut css = part("#workspace", 1.0 - shown);
   css.push_str("#layer-cover::box { background: transparent }");
   for (select, share) in PARTS {
      css.push_str(&part(select, share * percent));
   }
   Some(css)
}

/// The rule for the icons Discord paints in its blurple itself, for which the
/// web client has the theme's brand color.
fn brand(vars: &mut Vars<'_>) -> Option<String> {
   let color = vars.expand("var(--background-brand)").ok()?;
   let Color { r, g, b, .. } =
      parse_css_color(&color).filter(|&color| color != Color::rgb(0x58, 0x65, 0xF2))?;
   Some(format!(
      "#folder BlobMask::icon {{ brand-color: rgb({r}, {g}, {b}) }}"
   ))
}

/// The rules for what the web client draws unlike the native one: the window's
/// own buttons in the quieter of its text colors, and no line above the page.
fn like_the_web(vars: &mut Vars<'_>) -> Option<String> {
   let quiet = vars.expand("var(--interactive-text-default)").ok()?;
   let Color { r, g, b, .. } = parse_css_color(&quiet)?;
   let mut rules = format!(
      "#window-controls ::icon {{ color: rgb({r}, {g}, {b}) }} #app-body > div > div {{ \
       border-top-width: 0 }} #sidebar-frame::box {{ border-width: 0dpx }} #sidebar-nav {{ \
       margin-top: -1dpx }} #guild-header-row {{ margin-left: -2dpx }} #channel-list-box {{ \
       padding-left: 3dpx }}"
   );
   // The tokens of these names are see-through under a web theme, for its
   // picture to show behind the panels.
   for (name, select) in [
      ("base-low", "#channel-tabs-new, #channel-tabs-edge"),
      ("surface-high", "#autocomplete::box"),
   ] {
      if let Ok(color) = vars.expand(&format!("var(--background-{name})"))
         && let Some(Color { r, g, b, .. }) = parse_css_color(&color)
      {
         let _ = write!(rules, " {select} {{ background: rgb({r}, {g}, {b}) }}");
      }
   }
   Some(rules)
}

/// Whether `body` blurs what is behind its element.
fn blurs(body: &str) -> bool {
   declarations(body, 0)
      .filter_map(|said| said.said.ok())
      .any(|(name, value)| name.eq_ignore_ascii_case("backdrop-filter") && value.contains("blur("))
}

/// A fill as it is without the blur behind it, which isn't drawn here: less of
/// the text behind it is let through, as it would be sharp.
fn unblurred(mut prop: Prop) -> Prop {
   let denser = |color: &mut Color| {
      let through = u16::from(255 - color.a) * 7 / 20;
      color.a = 255 - u8::try_from(through).unwrap_or(u8::MAX);
   };
   match &mut prop {
      Prop::Background(color) => denser(color),
      Prop::Gradient(gradient) => {
         gradient
            .stops
            .iter_mut()
            .filter_map(|(color, _)| color.as_mut())
            .for_each(denser);
      },
      _ => {},
   }
   prop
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
      let mut found = Vec::new();
      for text in crate::read::list(list.head) {
         if web::is_open_tab(text) {
            self.tab_line(body)?;
            continue;
         }
         let before = found.len();
         if let Some(surface) = Surface::read(text) {
            found.push((text, Some(surface)));
         } else {
            let spread = web::spread(&web::settings(text));
            let surfaces = spread.iter().filter_map(|text| Surface::read(text));
            found.extend(surfaces.map(|surface| (text, Some(surface))));
         }
         if found.len() == before {
            found.push((text, None));
         }
      }
      if found.is_empty() {
         return Ok(());
      }
      if found.iter().all(|(_, surface)| surface.is_none()) {
         return self.rule(list.head, body, base, None);
      }
      let mut named = Vec::new();
      let mut others = Vec::new();
      for (text, surface) in found {
         match surface {
            Some(surface) => {
               if !named.contains(&surface) {
                  named.push(surface);
               }
            },
            None => match written(text) {
               Ok(_) => others.push(text),
               Err(why) => self.problem(list.at, why),
            },
         }
      }
      for surface in named {
         if !self.applies(surface) {
            continue;
         }
         if surface.is_settings() {
            self.settings(body)?;
         }
         let select = format!("{}{}", surface.select, surface.hover);
         let (before, first) = (self.props, self.rules.len());
         let urgent = self.important.len();
         if let Some(frame) = surface.frame() {
            // What it can't read is told of the surface itself, below.
            let problems = self.problems.len();
            _ = self.rule(frame.select, body, base, Some(frame));
            self.problems.truncate(problems);
         }
         if let Err(why) = self.rule(&select, body, base, Some(surface)) {
            self.problem(list.at, why);
         }
         self.lines(surface, body)?;
         if self.props > before {
            self.styled(surface);
            self.laid_out(surface, first)?;
         }
         if surface.part.is_some_and(Part::passes_on) {
            let [plain, important] = &mut self.passed_on;
            plain.extend(self.rules.drain(first..));
            important.extend(self.important.drain(urgent..));
         }
      }
      if others.is_empty() {
         return Ok(());
      }
      self.rule(&others.join(", "), body, base, None)
   }

   /// The color that `body` gives the line under an open tab by its variable.
   /// The line fades in, so it keeps the alpha it has.
   fn tab_line(&mut self, body: &str) -> Result<(), String> {
      let colors = declarations(body, 0)
         .filter_map(|said| said.said.ok())
         .filter(|&(name, _)| name == "--selected-tab-item-color")
         .map(|(_, color)| color)
         .collect::<Vec<_>>();
      let important = colors
         .iter()
         .rfind(|color| strip_important(color) != color.trim());
      let Some(color) = important.or_else(|| colors.last()) else {
         return Ok(());
      };
      self.rule(
         "TabBar #el > #el > #el::box",
         &format!("background-tint: {color}"),
         0,
         None,
      )
   }

   /// The fills that `body` gives the parts of the settings by its variables.
   fn settings(&mut self, body: &str) -> Result<(), String> {
      for (name, value) in declarations(body, 0).filter_map(|said| said.said.ok()) {
         let Some((_, select)) = SETTINGS_VARS.iter().find(|(known, _)| *known == name) else {
            continue;
         };
         let value = value.trim_end_matches("!important").trim_end();
         if let Some(Color { r, g, b, a }) = self
            .vars
            .expand(value)
            .ok()
            .as_deref()
            .and_then(parse_css_color)
         {
            let alpha = f32::from(a) / 255.0;
            self.rule(
               select,
               &format!("background: rgba({r}, {g}, {b}, {alpha:.3})"),
               0,
               None,
            )?;
         }
      }
      Ok(())
   }

   /// What `body` says of the lines around `surface`, for the elements that
   /// draw them here.
   fn lines(&mut self, surface: Surface, body: &str) -> Result<(), String> {
      let em = surface.part.map(|part| self.ems(part, body)[1]);
      for Said { said, .. } in declarations(body, 0) {
         let Some((name, value)) = said.ok().filter(|(name, _)| {
            name.eq_ignore_ascii_case("box-shadow")
               || name.starts_with("border")
               || name.starts_with("margin")
               || name.eq_ignore_ascii_case("color")
         }) else {
            continue;
         };
         let Ok((important, props)) = self.declaration(name, value, em) else {
            continue;
         };
         let end = if important { " !important" } else { "" };
         for prop in &props {
            for (select, line) in surface.lines(prop) {
               let line = line.replace(';', &format!("{end};"));
               self.rule(&select, &format!("{line}{end}"), 0, None)?;
            }
         }
      }
      Ok(())
   }

   /// Whether a rule for `surface` applies in this mode. As with variables, a
   /// darker or midnight variant only fills in where neither a rule for dark
   /// mode nor the other variant was: the client has a single dark mode.
   fn applies(&self, surface: Surface) -> bool {
      match surface.when {
         When::Always => true,
         When::Light => self.mode == ThemeMode::Light,
         When::Dark => self.mode == ThemeMode::Dark,
         When::Darker if self.look != DarkLook::Ash => {
            self.mode == ThemeMode::Dark && self.look == DarkLook::Dark
         },
         When::Midnight if self.look != DarkLook::Ash => {
            self.mode == ThemeMode::Dark && self.look == DarkLook::Onyx
         },
         When::Darker | When::Midnight => {
            self.mode == ThemeMode::Dark
               && self
                  .darkened
                  .iter()
                  .filter(|known| known.select == surface.select && known.hover == surface.hover)
                  .all(|known| known.when == surface.when)
         },
      }
   }

   /// Puts the layout the web has for the part `surface` is ahead of the first
   /// rules on it, those from `first` on.
   fn laid_out(&mut self, surface: Surface, first: usize) -> Result<(), String> {
      let Some(part) = surface
         .part
         .filter(|part| !self.based.contains(&part.select))
      else {
         return Ok(());
      };
      self.based.push(part.select);
      let rules = self.rules.split_off(first);
      let done = part
         .base
         .iter()
         .try_for_each(|&(select, body)| self.rule(select, body, 0, None));
      self.rules.extend(rules);
      done
   }

   /// The pixels an `em` comes to in a web rule with this `body`: for its
   /// `font-size`, and for all else.
   fn ems(&mut self, part: &Part, body: &str) -> [f32; 2] {
      let parent = part.parent_em();
      let size = declarations(body, 0)
         .filter_map(|said| said.said.ok())
         .filter(|(name, _)| name.eq_ignore_ascii_case("font-size"))
         .filter_map(|(name, value)| self.declaration(name, value, Some(parent)).ok())
         .last();
      let own = size.and_then(|(_, props)| {
         match props[..] {
            [Prop::FontSize(Len::Px(px) | Len::Dpx(px))] => Some(px),
            _ => None,
         }
      });
      [parent, own.unwrap_or_else(|| part.own_em())]
   }

   /// Notes that a rule styled `surface`, if it was for dark mode only.
   fn styled(&mut self, surface: Surface) {
      let when = match surface.when {
         When::Always if self.within_dark => When::Dark,
         When::Always | When::Light => return,
         when => when,
      };
      let styled = Darkened {
         select: surface.select,
         hover: surface.hover,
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
      let blurred = surface.is_some_and(Surface::is_settings) && blurs(body);
      let ems = surface
         .and_then(|surface| surface.part)
         .map(|part| self.ems(part, body));
      for Said { at, said } in declarations(body, base) {
         let skipped = |&(name, value): &(&str, &str)| {
            surface.is_some_and(|surface| !surface.styles(name, value))
         };
         if said.as_ref().is_ok_and(skipped) {
            continue;
         }
         let em = |name: &str| ems.map(|em| em[usize::from(!name.eq_ignore_ascii_case("font-size"))]);
         let called = |name| surface.and_then(|surface| surface.part).map_or(name, |part| part.called(name));
         match said
            .map(|(name, value)| (called(name), value))
            .and_then(|(name, value)| Ok((name, self.declaration(name, value, em(name))?)))
         {
            Ok((name, (important, said))) => {
               let said = match surface {
                  Some(surface) => {
                     let taken = said.into_iter().filter_map(|prop| surface.takes(prop));
                     Some(taken.map(|prop| if blurred { unblurred(prop) } else { prop }).collect::<Vec<_>>())
                        .filter(|said| !said.is_empty())
                  },
                  None => Some(said),
               };
               read.extend(said.map(|said| (at, important, (name, said))));
            },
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
         said.any(|prop| matches!(prop, Prop::Background(_) | Prop::Gradient(_)))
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
      cover.map_or(Ok(()), |(select, body)| self.rule(select, body, base, None))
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

   /// The properties of a declaration, and whether it is `!important`. `em`
   /// is what one comes to in pixels, where that is known.
   fn declaration(
      &mut self,
      name: &str,
      value: &str,
      em: Option<f32>,
   ) -> Result<(bool, Vec<Prop>), String> {
      if name.starts_with("--") {
         return Err("a variable goes in :root".to_owned());
      }
      let mut value = self.vars.expand(value)?;
      if let Some(em) = em.filter(|_| !name.eq_ignore_ascii_case("content")) {
         value = without_em(&value, em);
      }
      let bare = strip_important(&value);
      let name = name.to_ascii_lowercase();
      let picture = matches!(&*name, "background" | "background-image" | "content")
         .then(|| first_image(bare, self.images))
         .flatten();
      let props = match picture {
         Some(picture) => {
            let position = (name == "background")
               .then(|| picture_position(bare))
               .flatten();
            std::iter::once(Prop::Picture(picture)).chain(position).collect()
         },
         None => declaration(&name, bare)?,
      };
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
      images::ThemeImage,
      wallpaper::WallpaperFilter,
   };

   fn read(css: &str) -> Elements {
      ThemeSpec::parse_css(&format!(":root {{ --accent: #46aec5; }}\n{css}")).elements()
   }

   /// Stands for [`LIKE_THE_WEB`] in the texts of [`ends`].
   const WEB: &str = "like the web";
   /// The rules every web theme starts with.
   const LIKE_THE_WEB: &[&str] = &[
      "#window-controls ::icon",
      "#app-body > div > div",
      "#sidebar-frame::box",
      "#sidebar-nav",
      "#guild-header-row",
      "#channel-list-box",
      "#channel-tabs-new",
      "#channel-tabs-edge",
      "#autocomplete::box",
   ];

   /// The selectors of `sheet`'s rules, written as `texts`.
   fn ends(sheet: &Sheet, texts: &[&str]) {
      let texts = match texts.split_first() {
         Some((&WEB, rest)) => [LIKE_THE_WEB, rest].concat(),
         _ => texts.to_vec(),
      };
      let want = texts.iter().map(|text| Selector::parse(text).expect(text)).collect::<Vec<_>>();
      let found = sheet.rules.iter().map(|rule| rule.selector.clone()).collect::<Vec<_>>();
      assert_eq!(found, want, "{texts:?}");
   }

   #[test]
   fn what_lies_over_the_window_glows_as_on_the_web() {
      let found = read(
         ":is([role=\"menu\"], .popover_a, [class*=\"autocomplete_\"]) { box-shadow: 0 0 0 1px \
          #fff; backdrop-filter: blur(16px); }\n[role=\"menu\"] [role^=\"menuitem\"]:is(:hover, \
          [class*=\"focused_\"]) { background: #d6334a; color: #fff; }\n[class*=\"tooltip_\"] { \
          background: #0a050c; color: #f3f1f6; }\n[class*=\"tooltipPointer\"] { border-top-color: \
          #0a050c; }\n::-webkit-scrollbar-thumb { background-color: #333; border-color: \
          transparent; }",
      );
      assert!(found.problems.is_empty(), "{:?}", found.problems);
      ends(&found.dark, &[
         WEB,
         "#overlay-trap-* > #el > #el > ::box",
         "#overlay-trap-* > #el > #mh* > ::box",
         "#discovery-list > ::box",
         "#autocomplete::box",
         "#menu-item::text",
         "#menu-item::icon",
         "#menu-item-danger::text",
         "#menu-item-danger::icon",
         "#menu-item::box",
         "#menu-item-danger::box",
         "#mana-tooltip-of*::text",
         "#mana-tooltip-of* > ::box",
         "#mana-tooltip-of*::icon",
         "#rail-scrollbar::box",
         "#chat-scrollbar::box",
         "#menu-scrollbar::box",
      ]);
      let dark = parse_css_color("#0a050c").expect("a color");
      assert_eq!(*found.dark.rules[21].props, [Prop::TextColor(dark)]);
   }

   #[test]
   fn the_settings_are_the_dialog_that_holds_the_list_of_pages() {
      let window = ":is([class^=\"modal_\"], [class*=\" \
                    modal_\"]):has(:is([class^=\"navScroller_\"], [class*=\" navScroller_\"]))";
      let found = read(&format!(
         "{window} {{ background: linear-gradient(180deg, rgba(6, 3, 8, 0.6), rgba(6, 3, 8, \
          0.8)); backdrop-filter: blur(16px); border-color: #fff; }}\n{window} {{ \
          --background-base-lower: rgba(6, 3, 8, 0.4); --other: #fff; }}\n[class*=\"modal_\"] \
          [class*=\"sectionList_\"] [class*=\"item_\"][aria-current=\"page\"] {{ background: \
          #d6334a; box-shadow: inset 2px 0 0 #fff; color: #fff; }}\n[class*=\"modal_\"] \
          [class*=\"sectionList_\"] [class*=\"item_\"]:not([aria-current=\"page\"]):hover {{ \
          background: #fff; }}\n[class*=\"modal_\"] [class*=\"sectionLabel_\"] {{ color: #fff; \
          letter-spacing: 0.14em; }}\n[class*=\"modal_\"] [class*=\"contentHeader_\"] {{ \
          box-shadow: 0 1px 0 #fff; }}\n[class*=\"modal_\"] [class*=\"nav_\"] {{ box-shadow: 1px \
          0 0 #d6334a; }}"
      ));
      assert_eq!(found.problems, []);
      let rules = &found.dark.rules[LIKE_THE_WEB.len()..];
      ends(&found.dark, &[
         WEB,
         "#user-settings-sidebar-scroller > Text::text",
         // Its lines are its color where they say `currentColor`.
         "#user-settings-sidebar-scroller > Text::before",
         "#user-settings-sidebar-scroller > Text::after",
         r"#layer-trap-user-settings #\{\}-scrim #\{\} > ::box",
         r"#layer-trap-user-settings #\{\}-scrim #\{\}",
         "#user-settings-sidebar-landmark",
         "ActiveFill::box",
         "#us-* > ::box",
         "#user-settings-sidebar-scroller > #sunbird-* > ::box",
         r"#layer-trap-user-settings #\{\} > #el > #el > #el > ::box",
         "#user-settings-sidebar-landmark > ::box",
      ]);
      // Without the blur, 35% of what showed through still does.
      assert!(rules[3].props.iter().any(|prop| {
         matches!(prop, Prop::Gradient(gradient)
            if gradient.stops[0].0.is_some_and(|color| color.a == 220))
      }));
      let red = parse_css_color("#d6334a").expect("a color");
      assert_eq!(*rules[10].props, [Prop::BorderColor(red)]);
   }

   /// The rules a theme written for the web has for a heading of the settings,
   /// its lines, the open page's row and the buttons.
   #[test]
   fn a_heading_of_the_settings_has_the_lines_and_letters_of_the_web() {
      let found = read(
         ".sectionLabel_cR4ic2 { justify-content: center } .sectionLabel_cR4ic2::before { \
          content: \"\"; height: 2px; flex-grow: 1; background: linear-gradient(to left, #d6334a \
          50%, transparent) } .sectionLabel_cR4ic2::after { content: \"\"; height: 2px; \
          flex-grow: 1; background: linear-gradient(to right, #d6334a 50%, transparent) } \
          .label_cR4ic2 { color: #d6334a !important; margin: 0 5px } [class*=\"modal_\"] \
          [class*=\"sectionLabel_\"] { letter-spacing: 0.14em; color: #fff !important; }",
      );
      assert_eq!(found.problems, []);
      let red = parse_css_color("#d6334a").expect("a color");
      let text = Selector::parse("#user-settings-sidebar-scroller > Text::text").expect("text");
      let said = found
         .dark
         .rules
         .iter()
         .filter(|rule| rule.selector == text)
         .flat_map(|rule| rule.props.iter().cloned())
         .collect::<Vec<_>>();
      assert!(said.contains(&Prop::LetterSpacing(Len::Dpx(2.8))), "{said:?}");
      // The label's own color wins over the one the row passes on.
      assert_eq!(
         said
            .iter()
            .rfind(|prop| matches!(prop, Prop::TextColor(_))),
         Some(&Prop::TextColor(red))
      );
      assert!(found.dark.index.letters);
      for (side, corner) in [("before", 1), ("after", 3)] {
         let line = Selector::parse(&format!("#user-settings-sidebar-scroller > Text::{side}")).expect(side);
         let props = found
            .dark
            .rules
            .iter()
            .filter(|rule| rule.selector == line)
            .flat_map(|rule| rule.props.iter())
            .collect::<Vec<_>>();
         for want in [
            Prop::Join(crate::elements::props::Join::Text),
            Prop::Content(String::new()),
            Prop::FlexGrow(1.0),
            Prop::Size(Sizes::Size, Axis::Height, Len::Dpx(2.0)),
            Prop::Edge(Edges::Margin, corner, Len::Dpx(5.0)),
         ] {
            assert!(props.contains(&&want), "{side}: {want:?} in {props:?}");
         }
         assert!(props.iter().any(|prop| {
            matches!(prop, Prop::Gradient(gradient) if gradient.stops[0].0 == Some(red))
         }));
      }
   }

   /// Its heading is as wide as the list however many unnamed boxes lie
   /// between, and what a row of the list holds is not.
   #[test]
   fn a_heading_of_the_settings_is_as_wide_as_their_list_at_any_depth() {
      let found = read(".sectionLabel_cR4ic2::before { content: \"\"; flex-grow: 1 }");
      let named = |name: &'static [u8], container| {
         Level {
            name,
            container,
            ..Level::EMPTY
         }
      };
      let widened = |between: &[Level<'static>]| {
         let path = [
            &[named(b"user-settings-sidebar-scroller", true)],
            between,
            &[named(b"mana_gpui::components::text::Text", false), Level::EMPTY],
         ]
         .concat();
         found.dark.rules.iter().any(|rule| {
            rule.props.contains(&Prop::Size(Sizes::Size, Axis::Width, Len::Fraction(1.0)))
               && rule.selector.matches(&path)
         })
      };
      for depth in 0..5 {
         assert!(widened(&vec![Level::EMPTY; depth]), "{depth} between");
      }
      assert!(!widened(&[named(b"us-account", true)]));
      assert!(!widened(&[Level::EMPTY, named(b"us-account", true), Level::EMPTY]));
   }

   #[test]
   fn a_row_of_the_settings_and_a_button_are_known_by_their_hash() {
      let found = read(
         ".item_xyJHva.active_xyJHva { background: #d6334a; border-radius: 4px } \
          .item_xyJHva:hover { background: #111 } .button_F7qvhY { border-radius: 4px; \
          background: #111 } .vc-btn-primary { background: #111; border-radius: 4px }",
      );
      assert_eq!(found.problems, []);
      let rounds = |select: &str| {
         let select = Selector::parse(select).expect(select);
         let props = found
            .dark
            .rules
            .iter()
            .filter(|rule| rule.selector == select)
            .flat_map(|rule| rule.props.iter())
            .collect::<Vec<_>>();
         let filled = props.iter().any(|prop| matches!(prop, Prop::Background(_)));
         let round = Prop::Edge(Edges::Radius, 0, Len::Dpx(4.0));
         (filled, props.contains(&&round))
      };
      assert_eq!(rounds("ActiveFill::box"), (true, true));
      assert_eq!(rounds("#us-* > ::box"), (true, false));
      assert_eq!(
         rounds("#user-settings-sidebar-scroller > #sunbird-* > ::box"),
         (true, false)
      );
      assert_eq!(rounds("Button > *:not(#sunbird-*)::box"), (false, true));
      assert_eq!(rounds("#sunbird-*-primary::box"), (false, true));
   }

   /// All the properties of the rules for `select`.
   fn props_of(sheet: &Sheet, select: &str) -> Vec<Prop> {
      let select = Selector::parse(select).expect(select);
      sheet
         .rules
         .iter()
         .filter(|rule| rule.selector == select)
         .flat_map(|rule| rule.props.iter().cloned())
         .collect()
   }

   #[test]
   fn a_profile_has_the_picture_of_the_theme_behind_it() {
      let found = read(
         ":is(.user-profile-modal,.user-profile-modal-v2,.user-profile-popout):not(.custom-user-profile-theme)::before { \
          content: \"\"; position: absolute; width: 100%; height: 100%; background: \
          url(https://a.b/c.png) 77% 42%/cover no-repeat; background-attachment: scroll; filter: \
          brightness(0.5) blur(8px); border-radius: inherit; z-index: -1 }\n\
          .outer_P1YEjQ:not(.custom-user-profile-theme) { background: rgba(2, 1, 3, 0.6) }\n\
          .outer_P1YEjQ:not(.custom-user-profile-theme) .outer_rmCN9_ { background: rgba(3, 1, 4, \
          0.8) }",
      );
      assert_eq!(found.problems, []);
      let popout = props_of(&found.dark, "#profile-popout::before");
      assert_eq!(popout.iter().filter(|prop| matches!(prop, Prop::Picture(_))).count(), 1);
      assert!(popout.contains(&Prop::BackgroundOver(Color {
         r: 2,
         g: 1,
         b: 3,
         a: 153,
      })));
      let props = props_of(&found.dark, "#profile-modal::before");
      let last = |wanted: &dyn Fn(&Prop) -> bool| props.iter().rev().find(|prop| wanted(prop)).cloned();
      assert_eq!(
         last(&|prop| matches!(prop, Prop::Size(Sizes::Size, Axis::Width, _))),
         Some(Prop::Size(Sizes::Size, Axis::Width, Len::Dpx(960.0))),
         "a picture is cut to a size that is known"
      );
      assert!(matches!(
         last(&|prop| matches!(prop, Prop::Picture(_))),
         Some(Prop::Picture(ThemeImage::Url(url))) if url == "https://a.b/c.png"
      ));
      assert_eq!(
         last(&|prop| matches!(prop, Prop::PicturePosition(_))),
         Some(Prop::PicturePosition([0.77, 0.42]))
      );
      assert_eq!(
         last(&|prop| matches!(prop, Prop::PictureFilter(_))),
         Some(Prop::PictureFilter(WallpaperFilter {
            blur:       8.0,
            brightness: 0.5,
            saturate:   1.0,
         }))
      );
      assert_eq!(
         last(&|prop| matches!(prop, Prop::BackgroundOver(_))),
         Some(Prop::BackgroundOver(Color {
            r: 2,
            g: 1,
            b: 3,
            a: 153,
         }))
      );
      assert_eq!(props_of(&found.dark, "#profile-modal #profile"), [
         Prop::Background(Color {
            r: 3,
            g: 1,
            b: 4,
            a: 204,
         })
      ]);
   }

   #[test]
   fn an_important_color_of_an_open_tab_wins() {
      let found = read(
         ".top_6zZYhF .item_6zZYhF.selected_6zZYhF { --selected-tab-item-color: #f00 !important; \
          --selected-tab-item-color: #00f }",
      );
      let line = props_of(&found.dark, "TabBar #el > #el > #el::box");
      assert_eq!(line, [Prop::BackgroundTint(Color {
         r: 255,
         g: 0,
         b: 0,
         a: 255,
      })]);
   }

   #[test]
   fn the_line_under_an_open_tab_has_the_color_of_the_web() {
      let found = read(
         ".top_6zZYhF .item_6zZYhF.selected_6zZYhF { --selected-tab-item-color: var(--accent); \
          color: #fff }\n.custom-user-profile-theme .top_6zZYhF .item_6zZYhF.selected_6zZYhF { \
          --selected-tab-item-color: #000 }",
      );
      let line = props_of(&found.dark, "TabBar #el > #el > #el::box");
      assert_eq!(line, [Prop::BackgroundTint(Color {
         r: 0x46,
         g: 0xAE,
         b: 0xC5,
         a: 255,
      })]);
   }

   #[test]
   fn the_heading_of_the_messages_has_the_lines_and_letters_of_the_web() {
      let found = read(
         ".privateChannelsHeaderContainer_a { color: #d6334a } .headerText_Bce46W { display: flex; text-transform: uppercase; font-size: \
          14px; font-weight: 700; align-items: center } .headerText_Bce46W::before { content: \
          \"\"; height: 2px; flex-grow: 1; background: linear-gradient(to left, currentColor \
          50%, transparent); margin-right: 5px } .headerText_Bce46W::after { content: \"\"; \
          height: 2px; flex-grow: 1; background: linear-gradient(to right, currentColor 50%, \
          transparent); margin-left: 5px }",
      );
      assert_eq!(found.problems, []);
      assert!(found.dark.index.letters);
      let red = Prop::TextColor(parse_css_color("#d6334a").expect("a color"));
      let text = props_of(&found.dark, "#dm-header Text::text");
      for want in [&red, &Prop::Uppercase(true), &Prop::FontWeight(700.0)] {
         assert!(text.contains(want), "{want:?} in {text:?}");
      }
      for (side, corner) in [("before", 1), ("after", 3)] {
         let line = props_of(&found.dark, &format!("#dm-header Text::{side}"));
         for want in [
            // What `currentColor` stands for in its gradient.
            &red,
            &Prop::Join(crate::elements::props::Join::Text),
            &Prop::Content(String::new()),
            &Prop::FlexGrow(1.0),
            &Prop::Size(Sizes::Size, Axis::Height, Len::Dpx(2.0)),
            &Prop::Edge(Edges::Margin, corner, Len::Dpx(5.0)),
         ] {
            assert!(line.contains(want), "{side}: {want:?} in {line:?}");
         }
      }
   }

   #[test]
   fn a_dialog_without_a_border_loses_its_outline_alone() {
      let found = read(
         ":is(.root__KoJTP, .container_dvN-MP) { background: #111; border: none; box-shadow: \
          none }",
      );
      assert_eq!(found.problems, []);
      let props = props_of(
         &found.dark,
         r"#layer-trap-user-settings #\{\}-scrim #\{\} > ::box",
      );
      assert!(
         props.len() > 1
            && props.iter().all(|prop| matches!(prop, Prop::Edge(Edges::BorderWidth, ..))),
         "{props:?}"
      );
      assert_eq!(read(".root_a { border: none }").dark.rules.len(), 0);
   }

   #[test]
   fn the_open_row_is_filled_by_what_the_web_lays_over_it() {
      let found = read(
         ".interactive_zln_tS { transition: all .15s; border-radius: 4px } \
          .interactive_zln_tS::before { content: \"\"; right: 100%; border-radius: 4px } \
          .interactive_zln_tS:hover { background: #111 } \
          .interactive_zln_tS.interactiveSelected_zln_tS { background-color: rgba(0, 0, 0, 0); \
          color: #fff } .interactive_zln_tS.interactiveSelected_zln_tS::before { right: 0; \
          background: #d6334a; animation: slide .3s }",
      );
      assert_eq!(found.problems, []);
      let color = |text| parse_css_color(text).expect("a color");
      let round = Prop::Edge(Edges::Radius, 0, Len::Dpx(4.0));
      assert!(props_of(&found.dark, "#dm-list-box #list-row-*::box").contains(&round));
      assert_eq!(
         props_of(&found.dark, "#dm-list-box #list-row-hover::box"),
         [Prop::Background(color("#111"))]
      );
      assert_eq!(
         props_of(&found.dark, "#dm-list-box #list-row-selected::box"),
         [
            Prop::Background(color("rgba(0, 0, 0, 0)")),
            Prop::BackgroundOver(color("#d6334a")),
         ]
      );
   }

   #[test]
   fn a_line_beside_a_heading_is_as_far_off_in_ems_as_in_pixels() {
      for (own, far) in [("", 7.0), ("font-size: 28px; ", 14.0)] {
         let found = read(&format!(".label_cR4ic2 {{ {own}margin: 0 0.5em }}"));
         for (select, side) in [("before", 1), ("after", 3)] {
            let select = format!("#user-settings-sidebar-scroller > Text::{select}");
            assert_eq!(
               props_of(&found.dark, &select).last(),
               Some(&Prop::Edge(Edges::Margin, side, Len::Dpx(far)))
            );
         }
      }
   }

   #[test]
   fn a_kind_of_button_has_its_fill_and_the_color_of_its_border() {
      let found = read(
         ".secondary_F7qvhY { background: rgba(0, 0, 0, 0); border-color: #d6334a } \
          .secondary_F7qvhY:hover { border-color: #b0263b }",
      );
      assert_eq!(found.problems, []);
      let color = |text| parse_css_color(text).expect("a color");
      assert_eq!(
         props_of(&found.dark, "Button #button-secondary*::box"),
         [
            Prop::Background(color("rgba(0, 0, 0, 0)")),
            Prop::BorderColor(color("#d6334a")),
         ]
      );
      assert_eq!(
         props_of(&found.dark, "Button #button-secondary-hover::box"),
         [Prop::BorderColor(color("#b0263b"))]
      );
   }

   #[test]
   fn a_button_of_ours_keeps_the_corners_of_discords_own() {
      let discords = Selector::parse("Button > *:not(#sunbird-*)::box").expect("a selector");
      let level = |name: &'static [u8], target| {
         Level {
            name,
            target,
            container: false,
            ..Level::EMPTY
         }
      };
      let path = |id: &'static [u8]| {
         [
            level(b"mana_gpui::components::button::Button", Target::Div),
            level(id, Target::Div),
            level(b"", Target::Box),
         ]
      };
      assert!(discords.matches(&path(b"us-save")));
      assert!(!discords.matches(&path(b"sunbird-tree-1-2")));
      let ours = Selector::parse("#sunbird-*-primary::box").expect("a selector");
      assert!(ours.matches(&path(b"sunbird-tree-1-2-primary")));
      assert!(!ours.matches(&path(b"sunbird-tree-1-2")));
   }

   #[test]
   fn another_dialog_is_not_the_settings() {
      let found = read("[class^=\"modal_\"]:has(.footer_a) { background: #fff; }");
      assert!(
         found
            .dark
            .rules
            .iter()
            .all(|rule| { !format!("{:?}", rule.selector).contains("user-settings") })
      );
   }

   #[test]
   fn the_colors_of_one_element_are_the_last_rules_that_name_it() {
      let found = read(
         "#menu-item::box { background: #111; }\n#menu-item::box { background: #222; \
          }\n#menu-item::text { color: #fff; }\n#menu-item-danger::text { color: #f00; }",
      );
      let (fill, text) = found.dark.colors_of("menu-item");
      assert_eq!(fill, Some(Color::rgb(0x22, 0x22, 0x22)));
      assert_eq!(text, Some(Color::rgb(0xFF, 0xFF, 0xFF)));
      assert_eq!(found.dark.colors_of("nothing"), (None, None));
      let found = read("#menu-item { background: #123456; color: #fff; }");
      let (fill, text) = found.dark.colors_of("menu-item");
      assert_eq!(fill, Some(Color::rgb(0x12, 0x34, 0x56)));
      assert_eq!(text, Some(Color::rgb(0xFF, 0xFF, 0xFF)));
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
      ends(&found.dark, &[
         WEB,
         "#sidebar-nav",
         "#x",
         "#user-panels-host::before",
         "#user-panels-host",
         "#user-panels > #el::box",
         "#rail-nav",
         "#user-panels-host::before",
         "#member",
         "#member-list-aside",
      ]);
      let rules = &found.dark.rules;
      assert_eq!(rules[9].props.len(), 1, "no width");
      assert!(rules[10].props.len() > 1, "an ID keeps its layout");
      assert!(!rules[15].props.contains(&Prop::Hidden));
      assert_eq!(rules[16].block, Block::Hover);
      assert_eq!(
         rules[17].props[0],
         Prop::Background(Color::rgb(0x22, 0x22, 0x22))
      );
      assert_eq!(found.light.rules.len(), 19);
      assert_eq!(found.problems.len(), 1, "the class nothing stands for: {found:?}");
      assert_eq!(found.problems[0].line, 3);
   }

   #[test]
   fn the_strip_and_the_server_list_of_the_web_are_laid_out_here() {
      let found = read(
         ".panels_a { background: linear-gradient(#111, #222); box-shadow: 0 -1px 0 #fff; \
          }\n.wrapper_5dqHTG { margin-bottom: 72px; padding-top: 10px; background: #0000; \
          }\n.leading_3zSH5d { gap: 0; margin: 0 6px; }",
      );
      assert!(found.problems.is_empty(), "{found:?}");
      let rules = &found.dark.rules;
      ends(&found.dark, &[
         WEB,
         "#user-panels-host::before",
         "#user-panels-host",
         "#user-panels > #el::box",
         "#rail-nav",
         "#user-panels-host::before",
         "#rail-nav",
         "#nav-back",
      ]);
      assert_eq!(
         rules[13].props[1],
         Prop::BorderColor(Color::rgb(0xFF, 0xFF, 0xFF))
      );
      assert_eq!(rules[14].props[..], [Prop::Edge(
         Edges::Padding,
         0,
         Len::Dpx(10.0)
      )]);
      assert_eq!(rules[15].props[..], [Prop::Edge(
         Edges::Margin,
         3,
         Len::Dpx(12.0)
      )]);
   }

   #[test]
   fn a_shadow_that_is_a_line_is_drawn_as_one() {
      let found = read(
         "[class*=\"title_\"][class*=\"themed_\"] { box-shadow: 0 1px 0 #fff; \
          }\n[class*=\"membersWrap_\"] { box-shadow: inset 1px 0 0 #fff, 0 0 9px #000; }",
      );
      assert!(found.problems.is_empty(), "{found:?}");
      ends(&found.dark, &[
         "#channel-header::after",
         "#chat-pane",
         "#member-list-aside",
         "#member-list-aside::before",
      ]);
      let below = &found.dark.rules[0].props;
      assert!(
         below.contains(&Prop::Edge(Edges::Inset, 2, Len::Dpx(-2.0))),
         "{below:?}"
      );
      assert!(
         below.contains(&Prop::Background(Color::rgb(0xFF, 0xFF, 0xFF))),
         "{below:?}"
      );
      let beside = &found.dark.rules[3].props;
      assert!(
         beside.contains(&Prop::Edge(Edges::Inset, 3, Len::Dpx(0.0))),
         "{beside:?}"
      );
   }

   #[test]
   fn the_member_list_loses_the_line_beside_it_with_its_border() {
      let line = "#app-body > div > div > div:not([id]):nth-child(1)";
      let found = read(".membersWrap_a { border: none; }");
      let rule = found
         .dark
         .rules
         .iter()
         .find(|rule| Ok(&rule.selector) == Selector::parse(line).as_ref());
      assert_eq!(rule.expect("the line").props[..], [Prop::Background(
         Color::TRANSPARENT
      )]);
   }

   #[test]
   fn a_title_alone_is_not_the_bar_above_the_chat() {
      let found = read(".title_a { background: #fff; } .themed_a { background: #fff; }");
      assert!(
         !format!("{found:?}").contains("channel-header"),
         "{found:?}"
      );
   }

   #[test]
   fn a_member_under_the_pointer_is_lit_by_what_the_web_lights_in_it() {
      let found = read(
         ".membersWrap_a .member_b:hover .layout_c, .membersWrap_a .member_b \
          .childContainer_c:hover { background: #123456; }",
      );
      let rule = found.dark.rules.last().expect("the theme's rule");
      assert_eq!(rule.props[..], [Prop::Background(Color::rgb(
         0x12, 0x34, 0x56
      ))]);
      assert_eq!(rule.block, Block::Hover);
   }

   #[test]
   fn the_fill_in_the_message_box_lets_a_web_background_through() {
      let message_box = "#composer-area > div:not([id]):not(:nth-child(3))";
      let found = read(".channelTextArea_a { background: #123456; }");
      ends(&found.dark, &[message_box, &format!("{message_box} > div:nth-child(2)")]);
      assert_eq!(found.dark.rules[1].props[0], Prop::Background(Color::TRANSPARENT));
      let found = read(".channelTextArea_a { border-radius: 4px; }");
      ends(&found.dark, &[message_box]);
      let found = read(".channelTextArea_a { border-color: #123456; }");
      ends(&found.dark, &[
         "#composer-area ColorLayer::box",
         message_box,
      ]);
   }

   #[test]
   fn the_inside_of_the_message_box_has_the_fill_and_the_line_of_the_web() {
      let found = read(
         "[class*=\"channelTextArea_\"] [class*=\"scrollableContainer_\"] { background: \
          #12345680; box-shadow: inset 0 0 0 1px #fff; transition: none; }",
      );
      assert!(found.problems.is_empty(), "{found:?}");
      let rule = found.dark.rules.last().expect("the theme's rule");
      assert_eq!(
         rule.selector,
         Selector::parse("#composer-scroller::before").expect("a selector")
      );
      assert_eq!(rule.props[..], [
         Prop::Background(Color {
            a: 0x80,
            ..Color::rgb(0x12, 0x34, 0x56)
         }),
         Prop::BorderColor(Color::rgb(0xFF, 0xFF, 0xFF)),
      ]);
   }

   #[test]
   fn an_unread_marker_is_found_by_the_class_it_has_today() {
      let found = read(".item__o8_Xq { box-shadow: 0 0 3px 1px red; }");
      ends(&found.dark, &[WEB, "NativeHalfPill::box"]);
      let old = "[class*=\"listItem_\"] [class*=\"pill_\"] [class*=\"item_\"] { background: red; }";
      let found = read(old);
      assert!(
         found.dark.rules.is_empty(),
         "nothing is called a pill anymore: {found:?}"
      );
   }

   #[test]
   fn what_a_message_holds_is_named_by_the_web() {
      for (selector, native) in [
         (
            "[class*=\"messageListItem_\"] [class*=\"mentioned_\"]",
            &["#message-mentioned::box", "#message-mentioned-hover::box"][..],
         ),
         (
            "[class*=\"messageListItem_\"] [class*=\"mentioned_\"]::before",
            &["#message-mentioned-bar::box"],
         ),
         (
            "[class*=\"messageListItem_\"] [class*=\"message_\"]:hover",
            &["#message-hover::box", "#message-mentioned-hover::box"],
         ),
         (".wrapper_NDaLCQ", &[
            "#message-mention::box",
            "#message-mention-channel::box",
         ]),
         (".mention", &["#message-mention::box"]),
         ("[class*=\"markup_\"] code.inline", &[
            "#message-code-inline::box",
         ]),
         ("[class*=\"markup_\"] pre code", &[
            "#message-code-block::box",
         ]),
         (".markup_ku1OHH code", &[
            "#message-code-inline::box",
            "#message-code-block::box",
         ]),
         (
            "[class*=\"markup_\"] blockquote [class*=\"blockquoteDivider_\"]",
            &["#message-quote::box"],
         ),
         ("[class*=\"reaction_\"]", &[
            "#message-reaction::box",
            "#message-reaction-me::box",
         ]),
         ("[class*=\"reaction_\"][class*=\"reactionMe_\"]", &[
            "#message-reaction-me::box",
         ]),
      ] {
         let found = read(&format!("{selector} {{ background: red; padding: 2px; }}"));
         assert_eq!(found.problems, [], "{selector}");
         let ends_in = [&[WEB], native].concat();
         ends(&found.dark, &ends_in);
      }
      let found = read("code { background: red; }\n.wrapper_5dqHTG { background: red; }");
      assert_ne!(found.dark.rules.len(), 0);
   }

   #[test]
   fn the_shadows_of_a_tab_are_put_on_what_it_paints() {
      let found = read(
         ".vc-channeltabs-tab-selected { border-color: #fff; box-shadow: inset 0 -2px 0 red; }",
      );
      assert_eq!(found.problems, []);
      ends(&found.dark, &[
         WEB,
         "#channel-tab-selected::box",
         "#channel-tab-selected",
      ]);
      assert!(matches!(found.dark.rules[9].props[..], [Prop::Shadow(_)]));
      assert!(matches!(found.dark.rules[10].props[..], [
         Prop::BorderColor(_)
      ]));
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
   fn a_picked_dark_look_takes_its_own_web_rules() {
      let css = ".theme-dark .chat_a { border-radius: 1px } .theme-darker .chat_a { \
                 border-radius: 2px } .theme-midnight .chat_a { border-radius: 3px } \
                 .theme-darker { --a: #111 } .theme-midnight { --a: #222 }";
      for (look, count) in [("Ash", 1), ("Dark", 2), ("Onyx", 2)] {
         let mut spec = ThemeSpec::parse_css(css);
         spec
            .picked
            .insert("dark_look".to_owned(), serde_json::json!(look));
         let read = spec.elements();
         assert_eq!(read.dark.rules.len(), count, "{look}");
         assert_eq!(read.light.rules.len(), 0);
      }
   }

   #[test]
   fn shading_is_laid_once_on_the_window_and_again_on_its_parts() {
      let read = read(
         ":root { --background-shading: rgba(2, 1, 3, 0.6); } #chat-pane { background: #fff }",
      );
      assert_eq!(read.problems, []);
      let of = |rule: &Rule| {
         rule.props.iter().find_map(|prop| {
            match prop {
               Prop::Background(color) => Some(format!("{color:?}")),
               _ => None,
            }
         })
      };
      let said = read.dark.rules.iter().filter_map(of).collect::<Vec<_>>();
      assert_eq!(said.len(), 12);
      // 1 - 0.4 * 0.9
      assert!(said[0].contains("a: 163"), "{said:?}");
      assert!(
         said[11].contains("255"),
         "the theme's own comes last: {said:?}"
      );
      assert_eq!(
         self::tests::read("#chat-pane { background: #fff }")
            .dark
            .rules
            .len(),
         1
      );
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

   /// A variable goes to the scope it is written in, wherever the element
   /// rules take one without a word.
   #[test]
   fn a_variable_goes_to_the_scope_it_is_in() {
      let spec = ThemeSpec::parse_css(
         "--bare: 1; #a { gap: 1px; } .theme-dark { :root { --in-dark: 1; } .theme-light { \
          --never: 1; } }\n@media (prefers-color-scheme: light) { --in-light: 1; } .foo, :root { \
          --listed: 1; } --last: 1;",
      );
      assert_eq!(spec.root.keys().collect::<Vec<_>>(), ["--bare", "--last", "--listed"]);
      assert_eq!(spec.dark.keys().collect::<Vec<_>>(), ["--in-dark"]);
      assert_eq!(spec.light.keys().collect::<Vec<_>>(), ["--in-light"]);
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
                  ["#x", "#x::after", "#x::box", "#x::icon"]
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
