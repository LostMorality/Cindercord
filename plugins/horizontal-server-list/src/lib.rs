//! Puts the server list in a row across the window, with the options of the
//! Horizontal Server List theme.

use std::cell::RefCell;

use sunbird::plugin::{
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Choice,
      Kind,
      Select,
      Spec,
      SwitchSpec,
      Value,
   },
   tweaks::{
      Held,
      take,
   },
};
use sunbird_sdk::{
   RowAlign,
   horizontal_servers,
};

const POSITION: &str = "position";
const ALIGNMENT: &str = "alignment";
const REVERSE: &str = "reverse";

thread_local! {
   static ROW: RefCell<Option<Held>> = const { RefCell::new(None) };
}

fn define() {
   let choice = |value: &str, label: &str| {
      Choice {
         value: value.to_owned(),
         label: label.to_owned(),
      }
   };
   let spec = |key: &str, title: &str, description: &str, kind| {
      Spec {
         key: key.to_owned(),
         title: title.to_owned(),
         description: Some(description.to_owned()),
         kind,
      }
   };
   settings::define(&[
      spec(
         POSITION,
         "Position",
         "Which edge of the window the servers run along",
         Kind::Select(Select {
            options: vec![choice("top", "Top"), choice("bottom", "Bottom")],
            default: "top".to_owned(),
         }),
      ),
      spec(
         ALIGNMENT,
         "Alignment",
         "Where the servers sit when they do not fill the row",
         Kind::Select(Select {
            options: vec![
               choice("start", "Start"),
               choice("center", "Center"),
               choice("end", "End"),
            ],
            default: "start".to_owned(),
         }),
      ),
      spec(
         REVERSE,
         "Reverse order",
         "Starts with Home at the right",
         Kind::Switch(SwitchSpec {
            default: false,
            holds:   None,
         }),
      ),
   ]);
}

fn text(key: &str) -> String {
   match settings::get(key) {
      Value::Text(text) => text,
      _ => String::new(),
   }
}

/// Takes the row as the settings have it. The old one goes after, so the
/// list does not move back to the side in between.
fn apply() -> Result<(), String> {
   let align = match text(ALIGNMENT).as_str() {
      "center" => RowAlign::Center,
      "end" => RowAlign::End,
      _ => RowAlign::Start,
   };
   let reverse = matches!(settings::get(REVERSE), Value::Switch(true));
   let name = horizontal_servers(text(POSITION) == "bottom", align, reverse);
   let held = take(&name).map_err(|err| format!("server row: {}", err.name()))?;
   drop(ROW.replace(Some(held)));
   Ok(())
}

struct HorizontalServerList;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Shows the server list in a row across the top or bottom of the window (Desktop)",
   version: "1.0.0",
   author: "Cindercord",
   enabled: false,
)]
impl Plugin for HorizontalServerList {
   async fn init() -> Result<(), String> {
      define();
      apply()
   }

   async fn setting_changed(_key: String, _value: Value) {
      if let Err(err) = apply() {
         write(Level::Warn, &err);
      }
   }
}
