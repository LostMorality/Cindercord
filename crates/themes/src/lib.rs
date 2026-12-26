//! Shared Sunbird theme parser, semantic token mapper, and persistence layer.
//!
//! Platform-agnostic core consumed by desktop (`ManaTheme` semantic engine),
//! mobile, and the theme catalog / Settings UI.

pub mod aliases;
pub mod archive;
pub mod color;
mod color_fn;
pub mod css;
pub mod decode;
mod discord_vars;
pub mod elements;
pub mod equicord;
pub mod icon_packs;
pub mod icons;
pub mod images;
pub mod import;
pub mod imports;
pub mod layers;
pub mod length;
pub mod manifest;
pub mod mobile;
pub mod params;
mod read;
pub mod spec;
pub mod store;
pub mod wallpaper;

pub use color::{
   Color,
   Hsla,
   parse_css_color,
};
pub use css::{
   FontFace,
   ThemeMeta,
   ThemeMode,
};
pub use icons::icon_name;
pub use images::{
   DataImage,
   ImageKind,
   ThemeImage,
};
pub use manifest::ThemeManifest;
pub use params::{
   Param,
   ParamKind,
   Picked,
};
pub use spec::{
   FontFile,
   ResolvedPalette,
   ThemeSpec,
};
pub use wallpaper::{
   ThemeFonts,
   Wallpaper,
   WallpaperFilter,
   WallpaperSize,
};
pub use store::{
   InstalledTheme,
   ThemeConfig,
   list_themes,
   load_active_spec,
   load_config,
   read_contained_raw,
   read_contained_theme,
   save_config,
   theme_path,
   valid_theme_file,
};
