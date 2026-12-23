//! The original's sounds and soundpacks.

/// A sound the page lists.
pub struct Sound {
   pub id:       &'static str,
   pub name:     &'static str,
   /// The versions Discord bundles for a season.
   pub seasonal: &'static [&'static str],
}

/// What a soundpack plays in place of the usual sounds.
pub struct Pack {
   pub value: &'static str,
   pub label: &'static str,
   map:       &'static [(&'static str, &'static str)],
}

impl Pack {
   /// What the pack plays for `name`.
   pub fn sound(&self, name: &str) -> Option<&'static str> {
      self
         .map
         .iter()
         .find(|(usual, _)| *usual == name)
         .map(|&(_, sound)| sound)
   }
}

const fn sound(id: &'static str, name: &'static str, seasonal: &'static [&'static str]) -> Sound {
   Sound { id, name, seasonal }
}

const fn pack(
   value: &'static str,
   label: &'static str,
   map: &'static [(&'static str, &'static str)],
) -> Pack {
   Pack { value, label, map }
}

pub const SOUNDS: [Sound; 52] = [
   sound("activity_end", "Activity End", &[]),
   sound("activity_launch", "Activity Launch", &[]),
   sound("activity_user_join", "Activity User Join", &[]),
   sound("activity_user_left", "Activity User Left", &[]),
   sound("asmr_message1", "ASMR Message", &[]),
   sound("bit_message1", "Bit Message", &[]),
   sound("bop_message1", "Bop Message", &[]),
   sound("call_calling", "Call Calling", &[
      "halloween_call_calling",
      "winter_call_calling",
   ]),
   sound("call_ringing", "Call Ringing", &[
      "halloween_call_ringing",
      "winter_call_ringing",
      "call_ringing_beat",
      "call_ringing_snow_halation",
      "call_ringing_snowsgiving",
   ]),
   sound("clip_error", "Clip Error", &[]),
   sound("clip_save", "Clip Save", &[]),
   sound("ddr-down", "DDR Down", &[]),
   sound("ddr-left", "DDR Left", &[]),
   sound("ddr-right", "DDR Right", &[]),
   sound("ddr-up", "DDR Up", &[]),
   sound("deafen", "Deafen", &["halloween_deafen", "winter_deafen"]),
   sound("discodo", "Discodo", &[]),
   sound("disconnect", "Disconnect", &[
      "halloween_disconnect",
      "winter_disconnect",
   ]),
   sound("ducky_message1", "Ducky Message", &[]),
   sound("hang_status_select", "Hang Status Select", &[]),
   sound("highfive_clap", "Highfive Clap", &[]),
   sound("highfive_whistle", "Highfive Whistle", &[]),
   sound("human_man", "Human Man", &[]),
   sound("lofi_message1", "LoFi Message", &[]),
   sound("mention1", "Mention 1 (@role)", &[]),
   sound("mention2", "Mention 2 (@everyone)", &[]),
   sound("mention3", "Mention 3 (@here)", &[]),
   sound("message1", "Message 1 (Generic)", &["halloween_message1"]),
   sound("message2", "Message 2 (Reply in Server)", &[]),
   sound("message3", "Message 3 (DMs and Group DMs)", &[]),
   sound("mute", "Mute", &["halloween_mute", "winter_mute"]),
   sound("overlayunlock", "Overlay Unlock", &[]),
   sound(
      "poggermode_achievement_unlock",
      "Poggermode Achievement",
      &[],
   ),
   sound("poggermode_applause", "Poggermode Applause", &[]),
   sound("poggermode_enabled", "Poggermode Enabled", &[]),
   sound("poggermode_message_send", "Poggermode Message", &[]),
   sound("ptt_start", "PTT Start", &[]),
   sound("ptt_stop", "PTT Stop", &[]),
   sound("reconnect", "Reconnect", &[]),
   sound("robot_man", "Robot Man", &[]),
   sound("stage_waiting", "Stage Waiting", &[]),
   sound("stream_ended", "Stream Ended", &[]),
   sound("stream_started", "Stream Started", &[]),
   sound("stream_user_joined", "Stream User Joined", &[]),
   sound("stream_user_left", "Stream User Left", &[]),
   sound("success", "Success", &[]),
   sound("undeafen", "Undeafen", &[
      "halloween_undeafen",
      "winter_undeafen",
   ]),
   sound("unmute", "Unmute", &["halloween_unmute", "winter_unmute"]),
   sound("user_join", "User Join", &[
      "halloween_user_join",
      "winter_user_join",
   ]),
   sound("user_leave", "User Leave", &[
      "halloween_user_leave",
      "winter_user_leave",
   ]),
   sound("user_moved", "User Moved", &[]),
   sound("vibing_wumpus", "Vibing Wumpus", &[]),
];

pub const PACKS: [Pack; 9] = [
   pack("classic", "Classic", &[]),
   pack("retro", "Retro", &[("message1", "bit_message1")]),
   pack("bop", "Bubble", &[("message1", "bop_message1")]),
   pack("ducky", "Ducky", &[("message1", "ducky_message1")]),
   pack("lofi", "Lofi", &[("message1", "lofi_message1")]),
   pack("asmr", "Asmr", &[("message1", "asmr_message1")]),
   pack("discodo", "Discodo", &[("message1", "discodo")]),
   pack("halloween", "Halloween", &[
      ("message1", "halloween_message1"),
      ("call_calling", "halloween_call_calling"),
      ("call_ringing", "halloween_call_ringing"),
      ("deafen", "halloween_deafen"),
      ("disconnect", "halloween_disconnect"),
      ("mute", "halloween_mute"),
      ("undeafen", "halloween_undeafen"),
      ("unmute", "halloween_unmute"),
      ("user_join", "halloween_user_join"),
      ("user_leave", "halloween_user_leave"),
   ]),
   pack("winter_holiday", "Winter Holiday", &[
      ("call_calling", "winter_call_calling"),
      ("call_ringing", "winter_call_ringing"),
      ("deafen", "winter_deafen"),
      ("disconnect", "winter_disconnect"),
      ("mute", "winter_mute"),
      ("undeafen", "winter_undeafen"),
      ("unmute", "winter_unmute"),
      ("user_join", "winter_user_join"),
      ("user_leave", "winter_user_leave"),
   ]),
];

/// The usual sound `name` stands in for in a soundpack, else `name`.
pub fn usual(name: &str) -> &str {
   PACKS
      .iter()
      .flat_map(|pack| pack.map)
      .find(|&&(_, sound)| sound == name)
      .map_or(name, |&(usual, _)| usual)
}

/// The listed sound that `name` is, or is a seasonal version of.
pub fn listed(name: &str) -> Option<&'static Sound> {
   SOUNDS
      .iter()
      .find(|sound| sound.seasonal.contains(&name))
      .or_else(|| SOUNDS.iter().find(|sound| sound.id == name))
}
