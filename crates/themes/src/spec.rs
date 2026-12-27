//! Normalized [`ThemeSpec`] and mode-resolved [`ResolvedPalette`].

use std::{
   collections::BTreeMap,
   sync::Arc,
};

use crate::{
   aliases::build_token_map,
   color::{
      Color,
      parse_css_color,
      parse_number,
   },
   css::{
      DarkLook,
      FontFace,
      LOOK_PARAM,
      ThemeMeta,
      ThemeMode,
      Vars,
      parse_css,
      resolve_in_look,
   },
   discord_vars::changed_by,
   elements::Elements,
   images::{
      self,
      DATA_SCHEME,
      ImageTable,
      ThemeImage,
   },
   layers,
   manifest::ThemeManifest,
   params::Picked,
   wallpaper::{
      ThemeFonts,
      Wallpaper,
      parse_fonts,
      parse_wallpaper_with,
   },
};

/// Platform-agnostic theme specification before resolving against Discord's
/// current dark/light mode.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeSpec {
   pub meta:         ThemeMeta,
   pub root:         BTreeMap<String, String>,
   pub dark:         BTreeMap<String, String>,
   /// Dark mode in Discord's own Dark and Onyx looks, which stand in for
   /// `dark` when picked.
   pub darker:       BTreeMap<String, String>,
   pub midnight:     BTreeMap<String, String>,
   pub light:        BTreeMap<String, String>,
   pub radius_scale: Option<f32>,
   /// Whether it declares a `@shader background`, which shader-background
   /// draws behind its surfaces.
   pub has_shader:   bool,
   /// What was picked for its `@param`s, which [`ThemeSpec::resolve`] gives
   /// its CSS as `--param-<name>`.
   pub picked:       Picked,
   /// Pictures and fonts it inlined as `data:` URIs, by the key its
   /// `url(sunbird-data:<key>)` values name.
   pub images:       ImageTable,
   /// Its `@font-face` rules.
   pub font_faces:   Vec<FontFace>,
   /// Its stylesheet, empty for a manifest, then each merged onto it, which
   /// its element rules are read from.
   pub source:       Vec<String>,
}

/// Fully resolved token table and controls for a concrete [`ThemeMode`].
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedPalette {
   pub mode:         ThemeMode,
   pub tokens:       BTreeMap<String, Color>,
   pub radius_scale: Option<f32>,
   /// The picture it wants behind the window, from `--background-image`.
   pub wallpaper:    Option<Wallpaper>,
   /// Its `--main-font` and `--code-font` families.
   pub fonts:        ThemeFonts,
   /// Every custom property naming a picture (`--home-icon`, cursors,
   /// popout and modal images), by name.
   pub images:       BTreeMap<String, ThemeImage>,
   /// The `@font-face` files behind [`ResolvedPalette::fonts`], first usable
   /// source of each face.
   pub font_files:   Vec<FontFile>,
}

/// One downloadable or inlined font file a theme's families need.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontFile {
   pub family: String,
   pub weight: Option<String>,
   pub style:  Option<String>,
   pub source: ThemeImage,
}

/// Whether a face's `unicode-range` covers Latin text, so only the subset a
/// UI needs is fetched from a Google Fonts sheet.
fn covers_latin(range: Option<&str>) -> bool {
   range.is_none_or(|range| {
      range
         .split(',')
         .map(|part| part.trim().to_ascii_lowercase())
         .any(|part| part.starts_with("u+0000") || part.starts_with("u+0-") || part == "u+0041")
   })
}

fn font_files(faces: &[FontFace], fonts: &ThemeFonts, table: &ImageTable) -> Vec<FontFile> {
   let wanted = |family: &str| {
      fonts
         .main
         .iter()
         .chain(&fonts.code)
         .any(|name| name.eq_ignore_ascii_case(family))
   };
   faces
      .iter()
      .filter(|face| wanted(&face.family) && covers_latin(face.unicode_range.as_deref()))
      .filter_map(|face| {
         let source = face.sources.iter().find_map(|src| {
            if let Some(key) = src.strip_prefix(DATA_SCHEME) {
               return table
                  .get(key)
                  .map(|image| ThemeImage::Data(Arc::clone(image)));
            }
            let https = src.len() <= 2048
               && src
                  .get(..8)
                  .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
               && !src.contains(|c: char| c.is_whitespace() || c.is_control());
            https.then(|| ThemeImage::Url(src.clone()))
         })?;
         Some(FontFile {
            family: face.family.clone(),
            weight: face.weight.clone(),
            style: face.style.clone(),
            source,
         })
      })
      .take(32)
      .collect()
}

impl ResolvedPalette {
   #[must_use]
   #[allow(clippy::missing_const_for_fn)] // BTreeMap::is_empty is not const on stable
   pub fn is_active(&self) -> bool {
      !self.tokens.is_empty()
         || self.radius_scale.is_some()
         || self.wallpaper.is_some()
         || !self.fonts.is_empty()
   }

   /// This palette with every translucent token laid over an opaque
   /// backdrop: its lowest background made opaque, else `backdrop`. For a
   /// theme meant to show a background shader through its surfaces while
   /// none draws, so the window behind Discord doesn't show instead.
   #[must_use]
   pub fn opaque(&self, backdrop: Color) -> Self {
      let backdrop = self
         .tokens
         .get(LOWEST_BACKGROUND)
         .copied()
         .unwrap_or(backdrop)
         .with_alpha(u8::MAX);
      let tokens = self
         .tokens
         .iter()
         .map(|(name, &color)| {
            let laid = if color.a == u8::MAX {
               color
            } else {
               backdrop
                  .mix(color.with_alpha(u8::MAX), f32::from(color.a) / 255.0)
                  .with_alpha(u8::MAX)
            };
            (name.clone(), laid)
         })
         .collect();
      Self {
         tokens,
         ..self.clone()
      }
   }

   /// Whether any surface the window could show through is translucent.
   #[must_use]
   pub fn has_translucent_surfaces(&self) -> bool {
      self
         .tokens
         .iter()
         .any(|(name, color)| color.a < u8::MAX && is_surface_token(name))
   }

   /// This palette with its translucent surfaces laid over `backdrop` (the
   /// lowest background Discord would draw), leaving hover, selection and
   /// other overlay tints translucent. For a theme meant to show a picture or
   /// shader through its surfaces when nothing draws one, so the desktop
   /// never shows through Discord. Its lowest background is laid over
   /// `backdrop` first and every other surface over that.
   #[must_use]
   pub fn opaque_surfaces(&self, backdrop: Color) -> Self {
      let backdrop = backdrop.with_alpha(u8::MAX);
      let base = self
         .tokens
         .get(LOWEST_BACKGROUND)
         .map_or(backdrop, |&lowest| lay_over(backdrop, lowest));
      let tokens = self
         .tokens
         .iter()
         .map(|(name, &color)| {
            let laid = if name == LOWEST_BACKGROUND {
               base
            } else if color.a < u8::MAX && is_surface_token(name) {
               lay_over(base, color)
            } else {
               color
            };
            (name.clone(), laid)
         })
         .collect();
      Self {
         tokens,
         ..self.clone()
      }
   }
}

/// Popout and menu fills, which the original lays over the wallpaper
/// picture rather than over the app under them.
pub const POPOUT_TOKENS: &[&str] = &[
   "background-surface-higher",
   "background-surface-highest",
   "background-floating",
   "bg-surface-overlay",
];

impl ResolvedPalette {
   /// This palette with its see-through popout fills laid over `picture`, the
   /// wallpaper's average colour, so the app under a menu does not show.
   #[must_use]
   pub fn opaque_popouts(&self, picture: Color) -> Self {
      let picture = picture.with_alpha(u8::MAX);
      let tokens = self
         .tokens
         .iter()
         .map(|(name, &color)| {
            let laid = if color.a < u8::MAX && POPOUT_TOKENS.contains(&name.as_str()) {
               lay_over(picture, color)
            } else {
               color
            };
            (name.clone(), laid)
         })
         .collect();
      Self {
         tokens,
         ..self.clone()
      }
   }
}

/// `color` laid over opaque `under` by its alpha, opaque.
fn lay_over(under: Color, color: Color) -> Color {
   if color.a == u8::MAX {
      return color;
   }
   under
      .with_alpha(u8::MAX)
      .mix(color.with_alpha(u8::MAX), f32::from(color.a) / 255.0)
      .with_alpha(u8::MAX)
}

/// Whether Mana token `name` fills a panel, window, card, popout, modal or
/// input.
///
/// A translucent value there lets whatever is behind it show. Hover,
/// selection, mention and other overlay tints are not surfaces.
#[must_use]
pub fn is_surface_token(name: &str) -> bool {
   const SURFACES: &[&str] = &[
      "background-secondary",
      "background-accent",
      "chat-background-default",
      "home-background",
      "card-background-default",
      "channel-background-default",
      "modal-background",
      "modal-footer-background",
      "input-background-default",
      "channeltextarea-background",
      "chat-input-container-background",
   ];
   name.starts_with("background-base-")
      || name.starts_with("background-surface-")
      || name.starts_with("bg-base-")
      || name.starts_with("bg-surface-")
      || SURFACES.contains(&name)
}

/// The token under every other surface, which shader-background also clears
/// to while its shader compiles.
pub const LOWEST_BACKGROUND: &str = "background-base-lowest";

fn parse_float(raw: Option<&str>, range: std::ops::RangeInclusive<f32>) -> Option<f32> {
   let (v, unit) = parse_number(raw?.trim())?;
   let v = if unit.starts_with('%') { v / 100.0 } else { v };
   range.contains(&v).then_some(v)
}

fn extract_radius_scale(vars: &BTreeMap<String, String>) -> Option<f32> {
   parse_float(vars.get("--radius-scale").map(String::as_str), 0.0..=2.5)
}

impl ThemeSpec {
   /// Parses a `.theme.css` stylesheet.
   #[must_use]
   pub fn parse_css(css: &str) -> Self {
      let (css, images) = images::extract(css);
      let parsed = parse_css(&css);
      Self {
         radius_scale: extract_radius_scale(&parsed.root),
         meta:         parsed.meta,
         root:         parsed.root,
         dark:         parsed.dark,
         darker:       parsed.darker,
         midnight:     parsed.midnight,
         light:        parsed.light,
         has_shader:   crate::css::has_background_shader(&css),
         picked:       Picked::new(),
         images,
         font_faces:   parsed.font_faces,
         source:       vec![css],
      }
   }

   /// Its element rules, the rules for Discord's elements that tokens cannot
   /// say, read from each of its stylesheets in turn as one sheet.
   #[must_use]
   pub fn elements(&self) -> Elements {
      Elements::parse(&self.source, self)
   }

   /// This theme with `picked` for its `@param`s.
   #[must_use]
   pub fn with_picked(mut self, picked: Picked) -> Self {
      self.picked = picked;
      self
   }

   /// Whether its colors or element rules read a `@param`, so they change
   /// with what is picked for it.
   #[must_use]
   pub fn reads_params(&self) -> bool {
      !self.meta.params.is_empty()
         && (self.meta.params.iter().any(|param| param.name == LOOK_PARAM)
            || self.source.iter().any(|css| css.contains("--param-"))
            || [&self.root, &self.dark, &self.light]
               .into_iter()
               .flat_map(BTreeMap::values)
               .any(|value| value.contains("--param-")))
   }

   /// Parses a `.theme.json` manifest.
   pub fn parse_json(json: &str) -> Result<Self, serde_json::Error> {
      let manifest: ThemeManifest = serde_json::from_str(json)?;
      Ok(Self::from(manifest))
   }

   /// Parses either `.theme.json` or `.theme.css` based on file extension.
   pub fn parse_file(file_name: &str, content: &str) -> Result<Self, String> {
      let content = content.strip_prefix('\u{feff}').unwrap_or(content);
      if file_name.to_ascii_lowercase().ends_with(".json") {
         Self::parse_json(content).map_err(|err| format!("invalid theme json: {err}"))
      } else {
         Ok(Self::parse_css(content))
      }
   }

   /// Only the header metadata of a theme file, without decoding its
   /// colors or inlined pictures. `None` when a `.theme.json` is invalid.
   #[must_use]
   pub fn parse_meta(file_name: &str, content: &str) -> Option<ThemeMeta> {
      let content = content.strip_prefix('\u{feff}').unwrap_or(content);
      if file_name.to_ascii_lowercase().ends_with(".json") {
         Self::parse_json(content).ok().map(|spec| spec.meta)
      } else {
         Some(crate::css::parse_meta(content))
      }
   }

   /// Layers `overlay` (such as user quick-css) on top of `self`.
   #[must_use]
   pub fn merge(&self, overlay: &Self) -> Self {
      let mut out = self.clone();
      if !overlay.meta.name.is_empty() && out.meta.name.is_empty() {
         out.meta.name.clone_from(&overlay.meta.name);
      }
      if overlay.meta.mode.is_some() {
         out.meta.mode = overlay.meta.mode;
      }
      out.root.extend(
         overlay
            .root
            .iter()
            .map(|(k, v)| (k.clone(), v.clone())),
      );
      out.dark.extend(
         overlay
            .dark
            .iter()
            .map(|(k, v)| (k.clone(), v.clone())),
      );
      for (look, over) in [
         (&mut out.darker, &overlay.darker),
         (&mut out.midnight, &overlay.midnight),
      ] {
         look.extend(over.iter().map(|(k, v)| (k.clone(), v.clone())));
      }
      out.light.extend(
         overlay
            .light
            .iter()
            .map(|(k, v)| (k.clone(), v.clone())),
      );
      if overlay.radius_scale.is_some() {
         out.radius_scale = overlay.radius_scale;
      }
      out.has_shader |= overlay.has_shader;
      out.images.extend(
         overlay
            .images
            .iter()
            .map(|(k, v)| (k.clone(), Arc::clone(v))),
      );
      out.font_faces.extend(overlay.font_faces.iter().cloned());
      out.source.extend(overlay.source.iter().cloned());
      out
   }

   /// Resolves variables, aliases, and control flags for Discord's current
   /// `base_mode` (overridden by `@mode` when explicitly declared).
   #[must_use]
   pub fn resolve(&self, base_mode: ThemeMode) -> ResolvedPalette {
      let mode = self.meta.mode.unwrap_or(base_mode);
      let raw = self.vars(mode);
      let look = self.dark_look();
      let resolved_vars = resolve_in_look(&raw, mode, look);
      let radius_scale = extract_radius_scale(&resolved_vars).or(self.radius_scale);
      let mut tokens = build_token_map(&resolved_vars, mode);
      if mode == ThemeMode::Dark {
         let mut vars = Vars::new(&raw, mode).in_look(look);
         for name in changed_by(look).filter(|&name| !raw.contains_key(&format!("--{name}"))) {
            if tokens.contains_key(name) {
               continue;
            }
            let value = vars.get(&format!("--{name}")).ok();
            if let Some(color) = value.and_then(|value| parse_css_color(&value)) {
               tokens.insert(name.to_owned(), color);
            }
         }
      }
      let fonts = parse_fonts(&resolved_vars);
      let mut wallpaper = parse_wallpaper_with(&resolved_vars, &self.images);
      if let Some(wallpaper) = &mut wallpaper {
         wallpaper.layers = layers::read(
            &self.source,
            &mut Vars::new(&raw, mode).in_look(look),
            &self.images,
            mode,
         );
      }
      ResolvedPalette {
         mode,
         tokens,
         radius_scale,
         wallpaper,
         font_files: font_files(&self.font_faces, &fonts, &self.images),
         fonts,
         images: images::images_by_var(&resolved_vars, &self.images),
      }
   }

   /// The dark look picked for it, which only a theme that has more than one
   /// takes.
   pub(crate) fn dark_look(&self) -> DarkLook {
      self
         .meta
         .params
         .iter()
         .find(|param| param.name == LOOK_PARAM)
         .map_or_else(DarkLook::default, |param| {
            DarkLook::of(&param.css(&self.picked))
         })
   }

   /// Its variables in `mode`, `:root`'s, that mode's and its `@param`s', as
   /// written.
   pub(crate) fn vars(&self, mode: ThemeMode) -> BTreeMap<String, String> {
      let mut raw = self.root.clone();
      let scoped = match mode {
         ThemeMode::Dark => {
            match self.dark_look() {
               DarkLook::Dark if !self.darker.is_empty() => &self.darker,
               DarkLook::Onyx if !self.midnight.is_empty() => &self.midnight,
               _ => &self.dark,
            }
         },
         ThemeMode::Light => &self.light,
      };
      raw.extend(scoped.iter().map(|(k, v)| (k.clone(), v.clone())));
      for param in &self.meta.params {
         raw.insert(param.var(), param.css(&self.picked));
      }
      raw
   }

   /// Whether this theme produces any active override in dark or light mode.
   #[must_use]
   pub fn is_active(&self) -> bool {
      self.resolve(ThemeMode::Dark).is_active()
         || self.resolve(ThemeMode::Light).is_active()
         || !self.elements().is_empty()
   }
}

#[cfg(test)]
mod tests {
   use super::{
      LOWEST_BACKGROUND,
      ThemeSpec,
   };
   use crate::{
      Color,
      ThemeMode,
      params::Picked,
   };

   #[test]
   fn finds_a_background_shader_outside_comments() {
      let shader = ":root { --x: #fff; }\n@shader background {\n fn f() {}\n}";
      assert!(ThemeSpec::parse_css(shader).has_shader);
      assert!(ThemeSpec::parse_css("@shader background{}").has_shader);
      assert!(!ThemeSpec::parse_css("/* @shader background { } */").has_shader);
      assert!(!ThemeSpec::parse_css("@shader backgrounds {}").has_shader);
      assert!(!ThemeSpec::parse_css(":root { --x: #fff; }").has_shader);
      let json = r#"{ "shaders": { "background": "fn f() {}" } }"#;
      assert!(ThemeSpec::parse_json(json).unwrap().has_shader);
      let quick = ThemeSpec::parse_css(shader);
      assert!(ThemeSpec::default().merge(&quick).has_shader);
   }

   #[test]
   fn gives_its_params_to_its_css() {
      let spec = ThemeSpec::parse_css(
         "/*\n * @name Ink\n * @param ink color #ff0000 Ink\n * @param bold switch on\n */\n:root \
          { --text-default: var(--param-ink); }",
      );
      assert_eq!(spec.meta.name, "Ink");
      assert_eq!(spec.meta.params.len(), 2);
      assert!(spec.reads_params());
      assert_eq!(
         spec.resolve(ThemeMode::Dark).tokens["text-default"],
         Color::rgb(0xFF, 0, 0)
      );
      let picked = spec.with_picked(Picked::from([(
         "ink".to_owned(),
         serde_json::json!("#00ff00"),
      )]));
      assert_eq!(
         picked.resolve(ThemeMode::Light).tokens["text-default"],
         Color::rgb(0, 0xFF, 0)
      );
      let unread =
         ThemeSpec::parse_css("/* @param ink color #ff0000 */ :root { --text-default: #fff; }");
      assert!(!unread.reads_params());
      let json = r##"{ "params": [
         { "name": "ink", "kind": "color", "default": "#00f" },
         { "name": "bad name", "kind": "switch", "default": true }
      ], "tokens": { "text-default": "var(--param-ink)" } }"##;
      let manifest = ThemeSpec::parse_json(json).unwrap();
      assert_eq!(manifest.meta.params.len(), 1);
      assert_eq!(manifest.meta.params[0].label, "ink");
      assert_eq!(
         manifest.resolve(ThemeMode::Dark).tokens["text-default"],
         Color::rgb(0, 0, 0xFF)
      );
   }

   #[test]
   fn opaque_lays_translucent_tokens_over_the_lowest_background() {
      let spec = ThemeSpec::parse_css(
         ":root { --background-base-lowest: #20406080; --background-surface-high: #ffffff00; \
          --text-default: #ff0000; }",
      );
      let resolved = spec.resolve(ThemeMode::Dark);
      let opaque = resolved.opaque(Color::rgb(0, 0, 0));
      assert!(opaque.tokens.values().all(|color| color.a == u8::MAX));
      assert_eq!(
         opaque.tokens[LOWEST_BACKGROUND],
         Color::rgb(0x20, 0x40, 0x60)
      );
      assert_eq!(
         opaque.tokens["background-surface-high"],
         Color::rgb(0x20, 0x40, 0x60)
      );
      assert_eq!(opaque.tokens["text-default"], Color::rgb(0xFF, 0, 0));
      let half = ThemeSpec::parse_css(":root { --background-surface-high: #ffffff80; }")
         .resolve(ThemeMode::Dark)
         .opaque(Color::rgb(0, 0, 0));
      let high = half.tokens["background-surface-high"];
      assert!(
         (0x7F..=0x81).contains(&high.r) && high.a == u8::MAX,
         "{high:?}"
      );
   }

   #[test]
   fn opaque_popouts_lays_only_popout_fills_over_the_picture() {
      let resolved = ThemeSpec::parse_css(
         ":root { --background-surface-higher: #00000099; --background-surface-high: #00000033; \
          --background-base-lowest: #00000066; }",
      )
      .resolve(ThemeMode::Dark);
      let laid = resolved.opaque_popouts(Color::rgb(100, 100, 100));
      let higher = laid.tokens["background-surface-higher"];
      assert!(higher.a == u8::MAX && (39..=41).contains(&higher.r), "{higher:?}");
      assert_eq!(
         laid.tokens["background-surface-high"],
         resolved.tokens["background-surface-high"]
      );
      assert_eq!(laid.tokens[LOWEST_BACKGROUND], resolved.tokens[LOWEST_BACKGROUND]);
   }
}
