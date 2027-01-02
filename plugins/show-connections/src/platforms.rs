//! The services an account can be connected to.

/// The original's GithubIcon and WebsiteIcon.
const GITHUB: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 0C5.37 0 0 5.37 0 12c0 5.3 3.438 9.8 8.205 11.385.6.11.82-.26.82-.577v-2.17c-3.338.726-4.042-1.61-4.042-1.61-.546-1.387-1.333-1.757-1.333-1.757-1.09-.745.083-.73.083-.73 1.205.084 1.84 1.237 1.84 1.237 1.07 1.835 2.807 1.305 3.492.998.108-.775.42-1.305.763-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.467-2.38 1.235-3.22-.123-.303-.535-1.523.117-3.176 0 0 1.008-.322 3.3 1.23.957-.266 1.98-.398 3-.403 1.02.005 2.043.137 3 .403 2.29-1.552 3.297-1.23 3.297-1.23.653 1.653.24 2.873.118 3.176.77.84 1.233 1.91 1.233 3.22 0 4.61-2.803 5.625-5.475 5.92.43.37.823 1.102.823 2.222v3.293c0 .32.218.694.825.577C20.565 21.797 24 17.298 24 12c0-6.63-5.37-12-12-12z"/></svg>"#;
const WEBSITE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 2C6.486 2 2 6.486 2 12s4.486 10 10 10 10-4.486 10-10S17.514 2 12 2zM4 12c0-.899.156-1.762.431-2.569L6 11l2 2v2l2 2 1 1v1.931C7.061 19.436 4 16.072 4 12zm14.33 4.873C17.677 16.347 16.687 16 16 16v-1a2 2 0 0 0-2-2h-4v-3a2 2 0 0 0 2-2V7h1a2 2 0 0 0 2-2v-.411C17.928 5.778 20 8.65 20 12a7.947 7.947 0 0 1-1.67 4.873z"/></svg>"#;

/// Equicord's SoundcloudIcon: the client has no logo of this one.
const SOUNDCLOUD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M1 15.8q0 .4.3.7t.6.1q.3 0 .5-.2l.1-.6V13a.7.7 0 0 0-.2-.5.7.7 0 0 0-.6-.2.7.7 0 0 0-.5.2.7.7 0 0 0-.2.5zm2.4 1.3q0 .3.2.4a1 1 0 0 0 .5.2l.6-.2q.2-.1.2-.4v-6.8a.7.7 0 0 0-.3-.5.7.7 0 0 0-.5-.2.7.7 0 0 0-.5.2.7.7 0 0 0-.2.5zm2.3.3q0 .3.2.5a1 1 0 0 0 .6.1 1 1 0 0 0 .5-.1q.2-.2.2-.5v-6.2a.7.7 0 0 0-.2-.5.7.7 0 0 0-.5-.2.8.8 0 0 0-.6.2.7.7 0 0 0-.2.5zm2.4 0q0 .6.7.6.8 0 .8-.6v-10q0-.9-.6-1l-.6.2Q8 7 8 7.4zm2.3.3v-11q0-.4.4-.5a6 6 0 0 1 4.2.5q1.4.7 2.2 2t1 2.8q.6-.3 1.3-.3a3.4 3.4 0 0 1 2.5 1q1 1 1 2.4T22 17a3.4 3.4 0 0 1-2.5 1h-8.9a.2.2 0 0 1-.1-.1.3.3 0 0 1 0-.2"/></svg>"#;
/// The original's LinkIcon and CopyIcon.
pub const LINK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill-rule="evenodd" d="M10.59 13.41c.41.39.41 1.03 0 1.42-.39.39-1.03.39-1.42 0a5.003 5.003 0 0 1 0-7.07l3.54-3.54a5.003 5.003 0 0 1 7.07 0 5.003 5.003 0 0 1 0 7.07l-1.49 1.49c.01-.82-.12-1.64-.4-2.42l.47-.48a2.982 2.982 0 0 0 0-4.24 2.982 2.982 0 0 0-4.24 0l-3.53 3.53a2.982 2.982 0 0 0 0 4.24zm2.82-4.24c.39-.39 1.03-.39 1.42 0a5.003 5.003 0 0 1 0 7.07l-3.54 3.54a5.003 5.003 0 0 1-7.07 0 5.003 5.003 0 0 1 0-7.07l1.49-1.49c-.01.82.12 1.64.4 2.43l-.47.47a2.982 2.982 0 0 0 0 4.24 2.982 2.982 0 0 0 4.24 0l3.53-3.53a2.982 2.982 0 0 0 0-4.24.973.973 0 0 1 0-1.42z"/></svg>"#;
pub const COPY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M3 16a1 1 0 0 1-1-1v-5a8 8 0 0 1 8-8h5a1 1 0 0 1 1 1v.5a.5.5 0 0 1-.5.5H10a6 6 0 0 0-6 6v5.5a.5.5 0 0 1-.5.5H3Z"/><path d="M6 18a4 4 0 0 0 4 4h8a4 4 0 0 0 4-4v-4h-3a5 5 0 0 1-5-5V6h-4a4 4 0 0 0-4 4v8Z"/><path d="M21.73 12a3 3 0 0 0-.6-.88l-4.25-4.24a3 3 0 0 0-.88-.61V9a3 3 0 0 0 3 3h2.73Z"/></svg>"#;

/// Discord's own logo of a service in its colours, on a dark theme and on a
/// light one: the end of a picture's name in the client.
pub fn logo(kind: &str) -> Option<(&'static str, &'static str)> {
   let both = |name| Some((name, name));
   match kind {
      "amazon-music" => both("img_amazon_music"),
      "battlenet" => both("img_account_sync_battlenet_light_and_dark"),
      "bluesky" => both("img_account_sync_bluesky_light_and_dark"),
      "bungie" => Some(("img_bungie_dark", "img_bungie_light")),
      "crunchyroll" => both("img_account_sync_crunchyroll_light_and_dark"),
      "domain" => Some(("img_domain_dark", "img_domain_light")),
      "ebay" => both("img_account_sync_ebay_light_and_dark"),
      "epicgames" => Some(("img_account_sync_epic_dark_and_white", "img_account_sync_epic_light")),
      "facebook" => both("img_account_sync_facebook_light_and_dark"),
      "github" => Some(("img_account_sync_github_white", "img_account_sync_github_light")),
      "instagram" => both("img_account_sync_instagram_light_and_dark"),
      "leagueoflegends" => both("img_account_sync_league_of_legends_light_and_dark"),
      "letterboxd" => Some(("img_account_sync_letterboxd_dark", "img_account_sync_letterboxd_light")),
      "mastodon" => both("img_account_sync_mastodon_light_and_dark"),
      "meta_quest_or_horizon" => Some(("img_meta_quest", "img_meta_quest_light")),
      "paypal" => both("img_account_sync_paypal_light_and_dark"),
      "playstation" | "playstation-stg" => {
         Some(("img_account_sync_playstation_white", "img_account_sync_playstation_light"))
      },
      "reddit" => both("img_account_sync_reddit_light_and_dark"),
      "riotgames" => both("img_account_sync_riot_light_and_dark"),
      "roblox" => Some(("img_roblox_dark", "img_roblox_light")),
      "samsung" => both("img_account_sync_samsung_light_and_dark"),
      "skype" => both("img_account_sync_skype_light_and_dark"),
      "spotify" => both("img_account_sync_spotify_light_and_dark"),
      "steam" => Some(("img_account_sync_steam_white", "img_account_sync_steam_light")),
      "tiktok" => Some(("img_account_sync_tiktok_dark", "img_account_sync_tiktok_light")),
      "twitch" => both("img_account_sync_twitch_light_and_dark"),
      "twitter" => Some(("img_account_sync_x_dark", "img_account_sync_x_light")),
      "twitter_legacy" => both("img_account_sync_twitter_light_and_dark"),
      "xbox" => Some(("img_account_sync_xbox_white", "img_account_sync_xbox_light")),
      "youtube" => both("img_account_sync_youtube_light_and_dark"),
      _ => None,
   }
}

/// A service's logo in one colour, or its name where there is none to draw.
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
      "soundcloud" => Look::Svg(SOUNDCLOUD),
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
