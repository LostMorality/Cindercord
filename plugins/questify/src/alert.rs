//! The three alerts, each a notification and a sound of its own with a volume and a preview.

use crate::sunbird::plugin::{
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Value as Setting,
   },
   surfaces::call,
   ui::notify,
};

/// The sound select's value for no sound.
pub const NO_SOUND: &str = "none";

/// One of the three alerts and its settings keys.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Alert {
   Completed,
   New,
   Excluded,
}

impl Alert {
   pub const ALL: [Self; 3] = [Self::Completed, Self::New, Self::Excluded];

   pub const fn notify_key(self) -> &'static str {
      match self {
         Self::Completed => "notifyOnQuestComplete",
         Self::New => "notifyOnNewQuests",
         Self::Excluded => "notifyOnNewExcludedQuests",
      }
   }

   pub const fn sound_key(self) -> &'static str {
      match self {
         Self::Completed => "questCompletedAlertSound",
         Self::New => "newQuestAlertSound",
         Self::Excluded => "newExcludedQuestAlertSound",
      }
   }

   pub const fn volume_key(self) -> &'static str {
      match self {
         Self::Completed => "questCompletedAlertVolume",
         Self::New => "newQuestAlertVolume",
         Self::Excluded => "newExcludedQuestAlertVolume",
      }
   }

   pub const fn preview_key(self) -> &'static str {
      match self {
         Self::Completed => "questCompletedAlertPreview",
         Self::New => "newQuestAlertPreview",
         Self::Excluded => "newExcludedQuestAlertPreview",
      }
   }

   pub const fn default_notify(self) -> bool {
      !matches!(self, Self::Excluded)
   }

   pub const fn default_sound(self) -> &'static str {
      match self {
         Self::Completed => "bop_message1",
         Self::New => "discodo",
         Self::Excluded => NO_SOUND,
      }
   }

   pub fn from_preview_key(key: &str) -> Option<Self> {
      Self::ALL.into_iter().find(|alert| alert.preview_key() == key)
   }

   /// The notification switch.
   pub fn notifies(self) -> bool {
      match settings::get(self.notify_key()) {
         Setting::Switch(on) => on,
         _ => self.default_notify(),
      }
   }

   /// The picked sound, or `None` for no sound.
   pub fn sound(self) -> Option<String> {
      let sound = match settings::get(self.sound_key()) {
         Setting::Text(sound) => sound,
         _ => self.default_sound().to_owned(),
      };
      let sound = sound.trim();
      (!sound.is_empty() && sound != NO_SOUND).then(|| sound.to_owned())
   }

   /// The volume, 0 to 100.
   pub fn volume(self) -> f64 {
      match settings::get(self.volume_key()) {
         Setting::Number(volume) if volume.is_finite() => volume.clamp(0.0, 100.0),
         _ => 100.0,
      }
   }

   /// Plays the alert's sound, when one is picked, and returns the audio surface's id for it.
   pub fn play(self) -> Option<u64> {
      let sound = self.sound()?;
      let args = format!("{{\"sound\":{},\"volume\":{}}}", json_string(&sound), self.volume());
      match call("audio", "play", &args) {
         Ok(answer) => Value::parse(&answer).and_then(|answer| answer.get("id")?.unsigned()),
         Err(err) => {
            write(Level::Warn, &format!("alert sound {sound} didn't play: {}", err.name()));
            None
         },
      }
   }
}

pub fn json_string(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for ch in text.chars() {
      match ch {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\n' => out.push_str("\\n"),
         '\r' => out.push_str("\\r"),
         '\t' => out.push_str("\\t"),
         ch if u32::from(ch) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(ch))),
         ch => out.push(ch),
      }
   }
   out.push('"');
   out
}

/// The quest's name as the original shows it: upper case, without a trailing "QUEST".
fn normalize_name(name: &str) -> String {
   let upper = name.trim().to_uppercase();
   match upper.strip_suffix("QUEST") {
      Some(stripped) => stripped.trim().to_owned(),
      None => upper,
   }
}

pub fn notify_completed(name: &str) {
   notify(
      "Quest Completed!",
      Some(&format!("The {} Quest has completed.", normalize_name(name))),
      false,
   );
}

pub fn notify_new(quests: &[(String, String)], excluded: bool) {
   let (title, body) = match quests {
      [] => return,
      [(id, name)] if excluded => {
         (
            "New Excluded Quest Detected!",
            format!("The excluded {} Quest was detected. ID: {id}", normalize_name(name)),
         )
      },
      [(_, name)] => ("New Quest Detected!", format!("The {} Quest is now available.", normalize_name(name))),
      many if excluded => {
         (
            "New Excluded Quests Detected!",
            format!(
               "{} new excluded Quests were detected. Check the console for their Quest IDs.",
               many.len()
            ),
         )
      },
      many => ("New Quests Detected!", format!("{} new Quests are now available.", many.len())),
   };
   if excluded {
      let ids = quests.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>();
      write(Level::Info, &format!("new excluded quests: {}", ids.join(", ")));
   }
   notify(title, Some(&body), false);
}
