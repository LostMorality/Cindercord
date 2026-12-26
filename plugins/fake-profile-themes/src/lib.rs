mod preview;

use std::cell::{
   Cell,
   RefCell,
};

use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Response,
      Route,
   },
   discord_write::intercept_responses,
   entities::Body,
   host::{
      current_user,
      defer,
      sleep,
   },
   json::{
      Kind as JsonKind,
      Value as Json,
   },
   settings::{
      Choice,
      Field,
      FieldKind,
      Kind,
      Select,
      Spec,
      SwitchSpec,
      Value,
      define,
      define_page,
      get,
      set,
   },
   storage,
   ui::{
      copy,
      toast,
   },
};
use sunbird_sdk::Api;

/// Where earlier versions kept the last copied colors.
const STORED_PRIMARY: &str = "primary";
const STORED_ACCENT: &str = "accent";

const PRIMARY: &str = "primaryColor";
const ACCENT: &str = "accentColor";
const COPY: &str = "copy";
const PREVIEW: &str = "preview";
const NITRO_FIRST: &str = "nitroFirst";

const PREVIEW_TRIES: u32 = 60;
const PREVIEW_WAIT_MS: u32 = 2_000;

thread_local! {
   static INTERCEPTOR: RefCell<Option<Interceptor>> = const { RefCell::new(None) };
   /// The colors last read from the user's own bio.
   static OWN: Cell<Option<[u32; 2]>> = const { Cell::new(None) };
}

fn colour(text: &str) -> Option<u32> {
   let text = text.trim();
   let hex = text.strip_prefix('#').unwrap_or(text);
   if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
      return None;
   }
   u32::from_str_radix(hex, 16).ok()
}

fn stored(key: &str) -> u32 {
   storage::get(key)
      .and_then(|text| colour(text.trim_matches('"')))
      .unwrap_or(0)
}

fn picked(key: &str) -> u32 {
   match get(key) {
      Value::Text(text) => colour(&text).unwrap_or(0),
      _ => 0,
   }
}

/// Starts the color pickers with the colors of the user's own bio.
fn start_with(colors: [u32; 2]) {
   if OWN.replace(Some(colors)) == Some(colors) {
      return;
   }
   for (key, color) in [PRIMARY, ACCENT].into_iter().zip(colors) {
      if picked(key) != color {
         set(key, &Value::Text(format!("#{color:06x}")));
      }
   }
   let [primary, accent] = colors;
   preview::recolor(primary, accent);
}

/// `[#primary,#accent]` as invisible text, which a bio can hold.
fn encode(primary: u32, accent: u32) -> String {
   let message = format!("[#{primary:06x},#{accent:06x}]");
   let hidden: String = message
      .chars()
      .filter_map(|ch| char::from_u32(u32::from(ch) + 0xE0000))
      .collect();
   format!(" {hidden}")
}

/// The colors in the invisible text `bio` holds, if it has any.
fn decode(bio: &str) -> Option<[u32; 2]> {
   let ascii: String = bio
      .chars()
      .filter_map(|ch| u32::from(ch).checked_sub(0xE0000))
      .filter(|code| *code <= 0x7F)
      .filter_map(char::from_u32)
      .collect();
   // Existing bios may omit leading zeros. The editor always writes six digits.
   let hex = |value: &str| {
      if !(1..=6).contains(&value.len()) || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
         return None;
      }
      u32::from_str_radix(value, 16).ok()
   };
   ascii.split("[#").skip(1).find_map(|pair| {
      let (pair, _) = pair.split_once(']')?;
      let (primary, accent) = pair.split_once(",#")?;
      Some([hex(primary)?, hex(accent)?])
   })
}

/// The settings page, with the notice the preview takes the place of when the
/// client draws one.
fn define_settings(previewed: bool) {
   // The color source was a switch before.
   define(&[Spec {
      key:         NITRO_FIRST.to_owned(),
      title:       String::new(),
      description: None,
      kind:        Kind::Switch(SwitchSpec {
         default: true,
         holds:   None,
      }),
   }]);
   let fake_first = matches!(get(NITRO_FIRST), Value::Switch(false));

   let field = |key: &str, title: &str, description: &str, kind: FieldKind| {
      Field {
         key: key.to_owned(),
         title: title.to_owned(),
         description: (!description.is_empty()).then(|| description.to_owned()),
         kind,
      }
   };
   let choice = |value: &str, label: &str| {
      Choice {
         value: value.to_owned(),
         label: label.to_owned(),
      }
   };
   let color = |key: &str| FieldKind::Color(format!("#{:06x}", stored(key)));
   let mut page = vec![
      field(
         "heading:usage",
         "Usage",
         "After enabling this plugin, you will see custom colors in the profiles of other people \
          using compatible plugins.",
         FieldKind::Notice(false),
      ),
      field(
         "steps",
         "To set your own profile theme colors:",
         "\u{2014} Use the color pickers below to choose your colors\n\u{2014} Click the \"Copy \
          3y3\" button\n\u{2014} Paste the invisible text anywhere in your bio",
         FieldKind::Notice(false),
      ),
      field(
         "heading:colors",
         "Color pickers",
         "",
         FieldKind::Notice(false),
      ),
      field(PRIMARY, "Primary", "", color(STORED_PRIMARY)),
      field(ACCENT, "Accent", "", color(STORED_ACCENT)),
      field("row:copy", "", "", FieldKind::Notice(false)),
      field(COPY, "Copy 3y3", "", FieldKind::Basic(Kind::Button(None))),
   ];
   if previewed {
      page.extend([
         field(
            "heading:preview",
            "Preview",
            "",
            FieldKind::Notice(false),
         ),
         field(PREVIEW, "", "", FieldKind::Notice(false)),
      ]);
   }
   page.extend([
      field("heading:settings", "Settings", "", FieldKind::Notice(false)),
      field(
         NITRO_FIRST,
         "Nitro First",
         "Default color source if both are present",
         FieldKind::Basic(Kind::Select(Select {
            options: vec![
               choice("true", "Nitro colors"),
               choice("false", "Fake colors"),
            ],
            default: "true".to_owned(),
         })),
      ),
   ]);
   define_page(&page);
   if fake_first {
      set(NITRO_FIRST, &Value::Text("false".to_owned()));
   }
}

fn theme(profile: &Json) -> Option<[u32; 2]> {
   decode(&profile.get("bio")?.text()?)
}

fn apply(profile: &Json, colors: [u32; 2], prefer_nitro: bool) -> bool {
   if prefer_nitro
      && profile
         .get("theme_colors")
         .is_some_and(|value| !value.items().is_empty())
   {
      return false;
   }
   let [primary, accent] = colors;
   profile.set("theme_colors", &format!("[{primary},{accent}]"))
}

struct FakeProfileThemes;

#[sunbird_sdk::plugin(
   grants: [discord_write, gateway],
   platform: ["android", "desktop"],
   description: "Allows profile theming by hiding the colors in your bio thanks to invisible 3y3 encoding",
   version: "1.0.2",
   min_sunbird: "2026.12.25.1200",
   author: "michei69",
)]
impl Plugin for FakeProfileThemes {
   async fn init() -> Result<(), String> {
      let previewed = preview::embed(PREVIEW, stored(STORED_PRIMARY), stored(STORED_ACCENT)).is_ok();
      define_settings(previewed);
      if previewed {
         preview::recolor(picked(PRIMARY), picked(ACCENT));
         defer(0, 0);
      }
      INTERCEPTOR.set(Some(intercept_responses(0, &Route {
         method:   Some(Method::Get),
         endpoint: Api::Profile.into(),
      })));
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      // Nobody is signed in yet while Discord still loads, and their cache
      // entry can follow later.
      for _ in 0..PREVIEW_TRIES {
         if preview::introduce().await {
            break;
         }
         sleep(PREVIEW_WAIT_MS).await;
      }
   }

   async fn discord_rewrite_response(
      _tag: u32,
      _request: sunbird::plugin::discord::Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if !(200..300).contains(&status) {
         return None;
      }
      let json = body.json()?;
      let prefer_nitro = !matches!(get(NITRO_FIRST), Value::Text(first) if first == "false");
      let user = json
         .get("user_profile")
         .filter(|p| p.kind() == JsonKind::Object);
      let global = user
         .as_ref()
         .and_then(theme)
         .or_else(|| theme(&json.get("user")?));
      if let Some(colors) = global
         && let Some(id) = json.get("user").and_then(|user| user.get("id")?.unsigned())
         && current_user() == Some(id)
      {
         start_with(colors);
      }
      let mut changed = false;
      if let Some(colors) = global {
         if let Some(profile) = &user {
            changed = apply(profile, colors, prefer_nitro);
         } else {
            let [primary, accent] = colors;
            changed = json.set(
               "user_profile",
               &format!("{{\"theme_colors\":[{primary},{accent}]}}"),
            );
         }
      }
      if let Some(guild) = json.get("guild_member_profile")
         && let Some(colors) = theme(&guild).or(global.filter(|_| changed))
      {
         changed |= apply(&guild, colors, prefer_nitro);
      }
      // Phoenix only draws theme colors for a Nitro profile, so a profile
      // wearing fake ones is presented as one. The badges and the account's
      // real premium state are untouched.
      if changed
         && json
            .get("premium_type")
            .and_then(|premium| premium.unsigned())
            .unwrap_or(0)
            == 0
      {
         json.set("premium_type", "2");
      }
      None
   }

   async fn setting_changed(key: String, _value: Value) {
      if key == PRIMARY || key == ACCENT {
         preview::recolor(picked(PRIMARY), picked(ACCENT));
      }
   }

   async fn account_switched(_user: u64) {
      defer(0, 0);
   }

   async fn setting_pressed(key: String) {
      if key == COPY {
         copy(&encode(picked(PRIMARY), picked(ACCENT)));
         toast("Copied to clipboard!");
      }
   }
}
