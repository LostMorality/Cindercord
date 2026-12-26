//! The three alerts, each a notification and a sound of its own with a volume and a preview.

use std::cell::RefCell;

use sunbird_sdk::{
   NoticesOp,
   Surface,
};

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

thread_local! {
   /// The notifications on screen that open a quest.
   static OPENS: RefCell<Vec<(u64, String)>> = const { RefCell::new(Vec::new()) };
}

/// Shows a notification, a click on which opens `quest` where this client tells of clicks.
fn notify_about(quest: Option<&str>, title: &str, body: &str) {
   let args = format!("{{\"title\":{},\"body\":{}}}", json_string(title), json_string(body));
   let shown = call(Surface::Notices.name(), NoticesOp::Notify.name(), &args)
      .ok()
      .and_then(|answer| Value::parse(&answer)?.get("id")?.unsigned());
   match (shown, quest) {
      (None, _) => notify(title, Some(body), false),
      (Some(id), Some(quest)) => OPENS.with_borrow_mut(|opens| {
         // The last few are all that can still be on screen.
         if opens.len() >= 16 {
            opens.remove(0);
         }
         opens.push((id, quest.to_owned()));
      }),
      _ => {},
   }
}

/// The quest a click on notification `id` opens.
pub fn clicked(id: u64) -> Option<String> {
   OPENS.with_borrow_mut(|opens| {
      let at = opens.iter().position(|(open, _)| *open == id)?;
      Some(opens.remove(at).1)
   })
}

pub fn notify_completed(id: &str, name: &str) {
   notify_about(
      Some(id),
      "Quest Completed!",
      &format!("The {} Quest has completed.", normalize_name(name)),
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
   let quest = quests.first().filter(|_| !excluded).map(|(id, _)| id.as_str());
   notify_about(quest, title, &body);
}
