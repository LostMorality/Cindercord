//! The services an account can be connected to.

/// The original's GithubIcon and WebsiteIcon.
const GITHUB: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 0C5.37 0 0 5.37 0 12c0 5.3 3.438 9.8 8.205 11.385.6.11.82-.26.82-.577v-2.17c-3.338.726-4.042-1.61-4.042-1.61-.546-1.387-1.333-1.757-1.333-1.757-1.09-.745.083-.73.083-.73 1.205.084 1.84 1.237 1.84 1.237 1.07 1.835 2.807 1.305 3.492.998.108-.775.42-1.305.763-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.467-2.38 1.235-3.22-.123-.303-.535-1.523.117-3.176 0 0 1.008-.322 3.3 1.23.957-.266 1.98-.398 3-.403 1.02.005 2.043.137 3 .403 2.29-1.552 3.297-1.23 3.297-1.23.653 1.653.24 2.873.118 3.176.77.84 1.233 1.91 1.233 3.22 0 4.61-2.803 5.625-5.475 5.92.43.37.823 1.102.823 2.222v3.293c0 .32.218.694.825.577C20.565 21.797 24 17.298 24 12c0-6.63-5.37-12-12-12z"/></svg>"#;
const WEBSITE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 2C6.486 2 2 6.486 2 12s4.486 10 10 10 10-4.486 10-10S17.514 2 12 2zM4 12c0-.899.156-1.762.431-2.569L6 11l2 2v2l2 2 1 1v1.931C7.061 19.436 4 16.072 4 12zm14.33 4.873C17.677 16.347 16.687 16 16 16v-1a2 2 0 0 0-2-2h-4v-3a2 2 0 0 0 2-2V7h1a2 2 0 0 0 2-2v-.411C17.928 5.778 20 8.65 20 12a7.947 7.947 0 0 1-1.67 4.873z"/></svg>"#;

/// A service's logo, or its name where there is none to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
   Mana(&'static str),
   Svg(&'static str),
   Name(&'static str),
}

/// `None` for a service Discord does not know either.
pub fn look(kind: &str) -> Option<Look> {
   Some(match kind {
      "amazon-music" => Look::Name("Amazon Music"),
      "battlenet" => Look::Mana("BattlenetNeutral"),
      "bluesky" => Look::Mana("BlueskyNeutral"),
      "bungie" => Look::Name("Bungie.net"),
      "crunchyroll" => Look::Mana("CrunchyrollNeutral"),
      "domain" => Look::Svg(WEBSITE),
      "ebay" => Look::Name("eBay"),
      "epicgames" => Look::Mana("EpicGamesNeutral"),
      "facebook" => Look::Mana("FacebookNeutral"),
      "github" => Look::Svg(GITHUB),
      "instagram" => Look::Mana("InstagramNeutral"),
      "leagueoflegends" => Look::Mana("LeagueOfLegendsBrand"),
      "letterboxd" => Look::Name("Letterboxd"),
      "mastodon" => Look::Mana("MastodonNeutral"),
      "meta_quest_or_horizon" => Look::Name("Meta Quest"),
      "paypal" => Look::Name("PayPal"),
      "playstation" | "playstation-stg" => Look::Mana("PlaystationNeutral"),
      "reddit" => Look::Mana("RedditNeutral"),
      "riotgames" => Look::Mana("RiotGamesNeutral"),
      "roblox" => Look::Mana("RobloxNeutral"),
      "samsung" => Look::Name("Samsung Galaxy"),
      "skype" => Look::Name("Skype"),
      "soundcloud" => Look::Name("SoundCloud"),
      "spotify" => Look::Mana("SpotifyNeutral"),
      "steam" => Look::Mana("SteamNeutral"),
      "tiktok" => Look::Mana("TiktokNeutral"),
      "twitch" => Look::Mana("TwitchNeutral"),
      "twitter" => Look::Mana("XNeutral"),
      "twitter_legacy" => Look::Mana("TwitterNeutral"),
      "xbox" => Look::Mana("XboxNeutral"),
      "youtube" => Look::Mana("YoutubeNeutralAutoplayOnHover"),
      _ => return None,
   })
}

/// `text` as `encodeURIComponent` writes it.
pub fn escaped(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   for byte in text.bytes() {
      if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
         out.push(char::from(byte));
      } else {
         out.push_str(&format!("%{byte:02X}"));
      }
   }
   out
}

/// The account's page, `None` on a service without pages, whose names are
/// copied instead.
pub fn page(kind: &str, id: &str, name: &str) -> Option<String> {
   let (id, handle) = (escaped(id), escaped(name));
   Some(match kind {
      "bluesky" => format!("https://bsky.app/profile/{handle}"),
      "domain" => format!("https://{name}"),
      "ebay" => format!("https://www.ebay.com/usr/{handle}"),
      "github" => format!("https://github.com/{handle}"),
      "instagram" => format!("https://www.instagram.com/{handle}"),
      "letterboxd" => format!("https://letterboxd.com/{handle}/"),
      "mastodon" => {
         let (user, host) = name.trim_start_matches('@').split_once('@')?;
         format!("https://{host}/@{}", escaped(user))
      },
      "reddit" => format!("https://www.reddit.com/u/{handle}"),
      "roblox" => format!("https://roblox.com/users/{id}/profile"),
      "spotify" => format!("https://open.spotify.com/user/{id}"),
      "steam" => format!("https://steamcommunity.com/profiles/{id}"),
      "tiktok" => format!("https://www.tiktok.com/@{handle}"),
      "twitch" => format!("https://www.twitch.tv/{handle}"),
      "twitter" => format!("https://x.com/{handle}"),
      "twitter_legacy" => format!("https://twitter.com/{handle}"),
      "xbox" => format!("https://www.xbox.com/en-US/play/user/{handle}"),
      "youtube" => format!("https://www.youtube.com/channel/{id}"),
      _ => return None,
   })
}
