//! The parser against real community themes: the user's Equicord themes
//! folder when it exists (read only, each test skips a missing file), and a
//! system24 flavor with the `midnight` sheets it imports, kept as fixtures.

use std::{
   collections::BTreeMap,
   fs,
   path::{
      Path,
      PathBuf,
   },
};

use phoenix_themes::{
   Color,
   ImageKind,
   ThemeImage,
   ThemeMode,
   ThemeSpec,
   equicord,
   imports,
   parse_css_color,
};

fn equicord_theme(file: &str) -> Option<String> {
   let path = equicord::equicord_dir()?.join("themes").join(file);
   let text = fs::read_to_string(&path).ok();
   if text.is_none() {
      eprintln!("skipping: no {file} in the Equicord themes folder");
   }
   text
}

fn fixtures() -> PathBuf {
   Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
}

fn scratch(name: &str) -> PathBuf {
   let dir = std::env::temp_dir().join(format!("sb-real-{name}-{}", std::process::id()));
   let _ = fs::remove_dir_all(&dir);
   fs::create_dir_all(&dir).unwrap();
   dir
}

fn data_image<'a>(images: &'a BTreeMap<String, ThemeImage>, var: &str) -> &'a phoenix_themes::DataImage {
   match images.get(var) {
      Some(ThemeImage::Data(image)) => image,
      other => panic!("{var} is {other:?}"),
   }
}

/// Every resolved value written as a relative colour or `color-mix()` now
/// evaluates.
fn assert_colour_functions_parse(spec: &ThemeSpec) -> usize {
   let mut raw = spec.root.clone();
   raw.extend(spec.dark.clone());
   let resolved = phoenix_themes::css::resolve_all_vars(&raw, ThemeMode::Dark);
   let mut seen = 0;
   for (name, value) in &resolved {
      let lower = value.trim().to_ascii_lowercase();
      let is_fn = (lower.starts_with("hsl(from") || lower.starts_with("rgb(from") || lower.starts_with("color-mix("))
         && !lower.contains("var(");
      if is_fn {
         seen += 1;
         assert!(parse_css_color(value).is_some(), "{name}: {value}");
      }
   }
   seen
}

#[test]
fn antipops_svg_wallpaper_and_relative_colours() {
   let Some(css) = equicord_theme("AntiPops.theme.css") else {
      return;
   };
   let spec = ThemeSpec::parse_css(&css);
   let dark = spec.resolve(ThemeMode::Dark);
   let wallpaper = dark.wallpaper.as_ref().expect("a wallpaper");
   let image = wallpaper.data.as_ref().expect("an inlined wallpaper");
   assert_eq!(image.kind, ImageKind::Svg);
   assert_eq!(image.size, Some((1920, 1080)));
   assert_eq!(wallpaper.url, "");
   assert_eq!(data_image(&dark.images, "--home-icon").kind, ImageKind::Svg);
   assert!(!dark.tokens.is_empty());
   let functions = assert_colour_functions_parse(&spec);
   assert!(functions > 0, "no relative colours found");
}

#[test]
fn antipops_animated_keeps_its_webp_frames() {
   let Some(css) = equicord_theme("AntiPops-Animated.theme.css") else {
      return;
   };
   let spec = ThemeSpec::parse_css(&css);
   let webps: Vec<_> = spec
      .images
      .values()
      .filter(|image| image.kind == ImageKind::Webp)
      .collect();
   assert!(webps.len() >= 2, "{:?}", spec.images.values().collect::<Vec<_>>());
   assert!(webps.iter().all(|image| image.size.is_some()));
   assert!(spec.resolve(ThemeMode::Dark).wallpaper.is_some());
}

#[test]
fn snepvision_webp_wallpaper_cursors_and_imports() {
   let Some(css) = equicord_theme("SnepVision.theme.css") else {
      return;
   };
   let urls: Vec<_> = imports::find_imports(&css, None)
      .into_iter()
      .filter_map(|rule| rule.url)
      .collect();
   assert!(urls.iter().any(|url| url.contains("ClearVision")), "{urls:?}");
   let spec = ThemeSpec::parse_css(&css);
   let dark = spec.resolve(ThemeMode::Dark);
   let image = dark
      .wallpaper
      .as_ref()
      .and_then(|wallpaper| wallpaper.data.clone())
      .expect("an inlined wallpaper");
   assert_eq!(image.kind, ImageKind::Webp);
   let (w, h) = image.size.expect("a size");
   assert!(w > 100 && h > 100, "{w}x{h}");
   assert_eq!(data_image(&dark.images, "--snep-cursor").kind, ImageKind::Svg);
   assert_eq!(data_image(&dark.images, "--snep-still").kind, ImageKind::Webp);
}

#[test]
fn snepvision_gif_finds_the_animated_webp() {
   let Some(css) = equicord_theme("SnepVision-GIF.theme.css") else {
      return;
   };
   let spec = ThemeSpec::parse_css(&css);
   assert!(
      spec.images
         .values()
         .any(|image| image.kind == ImageKind::Webp && image.animated)
   );
}

#[test]
fn clearvision_sapphire_url_wallpaper() {
   let Some(css) = equicord_theme("ClearVision-v7-Sapphire-Vencord.css") else {
      return;
   };
   assert_eq!(imports::find_imports(&css, None).len(), 2);
   let dark = ThemeSpec::parse_css(&css).resolve(ThemeMode::Dark);
   let wallpaper = dark.wallpaper.expect("a wallpaper");
   assert_eq!(wallpaper.url, "https://clearvision.github.io/images/sapphire.jpg");
   assert!(wallpaper.data.is_none());
}

#[test]
fn real_equicord_settings_sync_offline() {
   let Some(root) = equicord::equicord_dir().filter(|dir| dir.join("settings").join("settings.json").is_file())
   else {
      eprintln!("skipping: no Equicord settings");
      return;
   };
   let settings = equicord::read_settings(&root).unwrap();
   let themes = scratch("sync");
   let offline = |_: &str| -> Result<Vec<u8>, String> { Err("offline".to_owned()) };
   let report = equicord::sync(&root, &themes, &offline).unwrap();
   for name in equicord::local_themes(&root) {
      assert!(themes.join(&name).is_file(), "{name} not copied: {report:?}");
   }
   if let Some(first) = settings.enabled.first() {
      assert_eq!(report.activation, equicord::Activation::Turn(first.clone()));
   }
   let listed = phoenix_themes::list_themes(&themes);
   assert_eq!(listed.len(), equicord::local_themes(&root).len());
   let _ = fs::remove_dir_all(&themes);
}

fn system24_themes_dir(with_imports: bool) -> PathBuf {
   let dir = scratch(if with_imports { "s24-imports" } else { "s24-bare" });
   let theme = fs::read_to_string(fixtures().join("system24-catppuccin.theme.css")).unwrap();
   fs::write(dir.join("system24.theme.css"), &theme).unwrap();
   if with_imports {
      let fixture = |url: &str| -> Result<Vec<u8>, String> {
         let file = match url {
            "https://refact0r.github.io/system24/build/system24.css" => "system24.css",
            "https://refact0r.github.io/midnight-discord/build/midnight.css" => "midnight.css",
            _ => return Err("not a fixture".to_owned()),
         };
         fs::read(fixtures().join(file)).map_err(|err| err.to_string())
      };
      let report = imports::fetch_imports(&theme, None, &dir.join(imports::CACHE_DIR), false, &fixture);
      assert_eq!(report.fetched.len(), 2, "{report:?}");
   }
   dir
}

#[test]
fn system24_maps_like_midnight_with_and_without_its_imports() {
   let rgb = |hex: &str| parse_css_color(hex).unwrap();
   for with_imports in [false, true] {
      let dir = system24_themes_dir(with_imports);
      let css = phoenix_themes::read_contained_theme(&dir, "system24.theme.css").unwrap();
      assert_eq!(css.contains("@container root style(--colors: on)"), with_imports);
      let dark = ThemeSpec::parse_css(&css).resolve(ThemeMode::Dark);
      let token = |name: &str| -> Color { dark.tokens.get(name).copied().unwrap_or_else(|| panic!("no {name}")) };
      assert_eq!(token("background-base-lowest"), rgb("#24273a"), "imports {with_imports}");
      assert_eq!(token("background-base-lower"), rgb("#24273a"));
      assert_eq!(token("chat-background-default"), rgb("#1e2030"));
      assert_eq!(token("text-default"), rgb("#b8c0e0"));
      assert_eq!(token("text-muted"), rgb("#5b6078"));
      assert_eq!(dark.fonts.main, ["DM Mono"]);
      assert_eq!(dark.fonts.code, ["DM Mono"]);
      assert!(dark.wallpaper.is_none());
      let _ = fs::remove_dir_all(&dir);
   }
}

#[test]
fn system24_mention_color_mix_evaluates() {
   let mixed = parse_css_color("color-mix(in hsl, #c6a0f6, transparent 90%)").unwrap();
   assert_eq!(mixed.with_alpha(255), parse_css_color("#c6a0f6").unwrap());
   assert_eq!(mixed.a, 26);
}

