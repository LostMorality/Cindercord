//! Discord's own web variables, for a theme that points at one it does not
//! set: the web client defines them under every theme.

use std::{
   collections::HashMap,
   sync::LazyLock,
};

use crate::css::{
   DarkLook,
   ThemeMode,
};

type Table = HashMap<&'static str, &'static str>;

#[derive(Default)]
struct Vars {
   /// Hue, saturation, lightness and alpha, each `--name` and `--name-hsl`.
   colors: Table,
   both:   Table,
   dark:   Table,
   /// What Discord's own Dark has otherwise than plain dark.
   darker: Table,
   /// The same for Onyx.
   onyx:   Table,
   light:  Table,
}

static VARS: LazyLock<Vars> = LazyLock::new(|| read(include_str!("discord_vars.txt")));

fn read(text: &'static str) -> Vars {
   let mut vars = Vars::default();
   let mut table = &mut vars.both;
   for line in text.lines() {
      match line {
         "[colors]" => table = &mut vars.colors,
         "[both]" => table = &mut vars.both,
         "[dark]" => table = &mut vars.dark,
         "[darker]" => table = &mut vars.darker,
         "[midnight]" => table = &mut vars.onyx,
         "[light]" => table = &mut vars.light,
         _ => {
            if let Some((name, value)) = line.split_once(' ').filter(|_| !line.starts_with('#')) {
               table.insert(name, value);
            }
         },
      }
   }
   vars
}

impl Vars {
   /// What `look` has otherwise than plain dark.
   const fn of_look(&self, look: DarkLook) -> Option<&Table> {
      match look {
         DarkLook::Ash => None,
         DarkLook::Dark => Some(&self.darker),
         DarkLook::Onyx => Some(&self.onyx),
      }
   }
}

/// The names of the variables `look` has otherwise than plain dark.
pub fn changed_by(look: DarkLook) -> impl Iterator<Item = &'static str> {
   VARS
      .of_look(look)
      .into_iter()
      .flat_map(|table| table.keys().copied())
}

/// Discord's value of the custom property `name` in `mode`, whose dark is
/// `look`, which may point at others with `var()`.
pub fn discord_var(name: &str, mode: ThemeMode, look: DarkLook) -> Option<String> {
   let name = name.strip_prefix("--")?;
   let vars = &*VARS;
   let (scoped, look) = match mode {
      ThemeMode::Dark => (&vars.dark, vars.of_look(look)),
      ThemeMode::Light => (&vars.light, None),
   };
   if let Some(value) = look
      .and_then(|table| table.get(name))
      .or_else(|| scoped.get(name))
      .or_else(|| vars.both.get(name))
   {
      return Some((*value).to_owned());
   }
   let color = name.strip_suffix("-hsl").unwrap_or(name);
   let mut parts = vars.colors.get(color)?.split(' ');
   let (hue, saturation, lightness) = (parts.next()?, parts.next()?, parts.next()?);
   if color.len() < name.len() {
      return Some(format!("{hue} {saturation}% {lightness}%"));
   }
   let alpha = parts.next().unwrap_or("1");
   Some(format!("hsl(var(--{color}-hsl)/{alpha})"))
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::{
      ThemeSpec,
      color::parse_css_color,
      css::Vars as Resolver,
   };

   #[test]
   fn every_value_resolves() {
      let none = std::collections::BTreeMap::new();
      for mode in [ThemeMode::Dark, ThemeMode::Light] {
         let vars = &*VARS;
         let scoped = if mode == ThemeMode::Dark { &vars.dark } else { &vars.light };
         assert!(vars.colors.len() > 1000 && scoped.len() > 400);
         let mut resolver = Resolver::new(&none, mode);
         for name in vars.colors.keys().chain(scoped.keys()) {
            let value = resolver.get(&format!("--{name}")).unwrap();
            assert!(parse_css_color(&value).is_some(), "{name}: {value}");
         }
         for look in [DarkLook::Dark, DarkLook::Onyx] {
            let mut resolver = Resolver::new(&none, ThemeMode::Dark).in_look(look);
            assert!(changed_by(look).count() > 100);
            for name in changed_by(look) {
               let value = resolver.get(&format!("--{name}")).unwrap();
               assert!(parse_css_color(&value).is_some(), "{name}: {value}");
            }
         }
         for name in vars.both.keys() {
            let value = resolver.get(&format!("--{name}")).unwrap();
            assert!(!value.contains("var("), "{name}: {value}");
         }
      }
   }

   #[test]
   fn a_theme_pointing_at_discords_colors_has_them() {
      let spec = ThemeSpec::parse_css(
         ".theme-midnight { --background-base-low: var(--neutral-88); --text-default: var(--text-strong); }
          .theme-light { --background-base-low: hsl(var(--primary-630-hsl) / 0.5); }",
      );
      let dark = spec.resolve(ThemeMode::Dark).tokens;
      assert_eq!(dark["background-base-low"], parse_css_color("hsl(225 8% 9.804%)").unwrap());
      assert!(dark.contains_key("text-default"));
      assert!(!dark.contains_key("text-strong"), "only what the theme sets is themed");
      let light = spec.resolve(ThemeMode::Light).tokens;
      assert_eq!(light["background-base-low"], parse_css_color("hsl(220 6.522% 18.039% / 0.5)").unwrap());
   }

   #[test]
   fn the_themes_own_value_comes_first() {
      let spec = ThemeSpec::parse_css(
         ":root { --neutral-82: #102030; --panel: var(--background-base-low, red); --background-surface-high: var(--panel); }",
      );
      let dark = spec.resolve(ThemeMode::Dark).tokens;
      assert_eq!(dark["background-surface-high"], parse_css_color("#102030").unwrap());
   }
}
