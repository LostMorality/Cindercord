use std::cell::RefCell;

use sunbird::plugin::{
   appearance::{
      Look,
      LookError,
      theme_css,
   },
   log::{
      Level,
      write,
   },
   settings::{
      Field,
      FieldKind,
      Kind,
      Value,
      define_page,
      set,
   },
   surfaces::call,
};
use sunbird_sdk::{
   SettingsPagesOp,
   Surface,
};

const COLOR: &str = "color";
const DEFAULT: &str = "#313338";
const RESET: &str = "resetColor";
/// The colors the picker offers, where the client takes them.
const FIELDS: &str = r##"{"fields":{"color":{"presets":[
   "#1E1514","#172019","#13171B","#1C1C28","#402D2D",
   "#3A483D","#344242","#313D4B","#2D2F47","#322B42",
   "#3C2E42","#422938","#b6908f","#bfa088","#d3c77d",
   "#86ac86","#88aab3","#8693b5","#8a89ba","#ad94bb"
]}}}"##;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "color",
      title = "Theme Color",
      description = "Add a color to your Discord client theme",
      default = DEFAULT,
      color
   )]
   color: String,
}

thread_local! {
   static SHOWN: RefCell<Option<Look>> = const { RefCell::new(None) };
}

/// Only Discord's backgrounds follow the color, and the rest keeps the shades
/// of its light or dark mode, so each mode gets one its text reads on: a light
/// color is darkened in dark mode, and a dark one lightened in light mode. The
/// original only warns about such a color.
fn css(color: &str) -> Option<String> {
   let digits = color.trim().trim_start_matches('#');
   if digits.len() != 6 || !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
      return None;
   }
   let rgb = u32::from_str_radix(digits, 16).ok()?;
   let [_, red, green, blue] = rgb.to_be_bytes().map(u32::from);
   let luma = (red * 299 + green * 587 + blue * 114) / 1000;
   let hex = |shade: &dyn Fn(u32) -> u32| {
      let [red, green, blue] = [red, green, blue].map(shade);
      format!("#{red:02x}{green:02x}{blue:02x}")
   };
   let dark = hex(&|channel| channel.saturating_sub(luma.saturating_sub(50)));
   let light = hex(&|channel| (channel + 215_u32.saturating_sub(luma)).min(255));
   // Discord's own code background is a veil of its blue.
   Some(format!(
      ":root {{ --background-code: #00000026; }} .theme-dark {{ --background-secondary: {dark}; \
       }} .theme-light {{ --background-secondary: {light}; }}"
   ))
}

fn show(color: &str) -> Result<(), String> {
   let css = css(color).ok_or_else(|| format!("{color:?} is not a color"))?;
   let look = theme_css(&css).map_err(|err| {
      match err {
         LookError::Failed(why) => why,
         LookError::NotOnThisPlatform => "this Discord build can't be themed".to_owned(),
      }
   })?;
   SHOWN.set(Some(look));
   Ok(())
}

fn define_settings() {
   let mut page = Options::specs().to_vec();
   page.extend([
      Field {
         key:         "row:reset".to_owned(),
         title:       String::new(),
         description: None,
         kind:        FieldKind::Notice(false),
      },
      Field {
         key:         RESET.to_owned(),
         title:       "Reset Theme Color".to_owned(),
         description: Some("primary".to_owned()),
         kind:        FieldKind::Basic(Kind::Button(None)),
      },
   ]);
   define_page(&page);
}

struct ClientTheme;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [surfaces],
   description: "Recreation of the old client theme experiment. Add a color to your Discord client theme",
   version: "0.1.3",
   min_sunbird: "2026.12.19.2012",
   author: "rainyyyz",
)]
impl Plugin for ClientTheme {
   async fn init() -> Result<(), String> {
      define_settings();
      let _ = call(
         Surface::SettingsPages.name(),
         SettingsPagesOp::StyleFields.name(),
         FIELDS,
      );
      show(&Options::load().color)
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      if let Err(err) = show(&options.color) {
         write(Level::Warn, &format!("the old color stays: {err}"));
      }
   }

   async fn setting_pressed(key: String) {
      if key == RESET {
         set(COLOR, &Value::Text(DEFAULT.to_owned()));
      }
   }
}
