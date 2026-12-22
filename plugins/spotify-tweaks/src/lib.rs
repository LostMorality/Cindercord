#[derive(sunbird_sdk::Settings)]
#[expect(dead_code, reason = "the host reads these switches itself")]
struct Options {
   #[setting(
      key = "keepPlayingInVoice",
      title = "No auto-pause",
      description = "Keep Spotify playing after 30 seconds of talking in voice",
      default = true,
      tweak = SpotifyKeepPlayingInVoice
   )]
   keep_playing_in_voice:   bool,
   #[setting(
      key = "keepActivityWhenIdle",
      title = "Keep activity while idle",
      description = "Keep showing what you listen to when you go idle",
      default = false,
      tweak = SpotifyKeepActivityWhenIdle
   )]
   keep_activity_when_idle: bool,
   #[setting(
      key = "premium",
      title = "Free Listen Along",
      description = "Treat your Spotify account as Premium so Listen Along works on a free one",
      default = true,
      tweak = SpotifyPremium
   )]
   premium:                 bool,
}

struct SpotifyTweaks;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Keeps Spotify playing while you talk in voice, keeps its activity while you are idle and lets free accounts use Listen Along",
   version: "0.3.1-cc.1",
   author: "spikers",
)]
impl Plugin for SpotifyTweaks {}
