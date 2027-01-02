//! What the Spotify account linked to Discord plays, over Spotify's web API
//! with the access token Discord gives its own client for it.

use std::cell::Cell;

use crate::{
   Track,
   sunbird::plugin::{
      discord,
      host::now,
      http::{
         Method,
         Request,
         fetch,
      },
      json::Value,
   },
   text,
};

const PLAYER: &str = "https://api.spotify.com/v1/me/player";
/// How long to leave Spotify alone where it doesn't say.
const WAIT_SECONDS: u64 = 30;

thread_local! {
   /// Nothing is asked before this, as Spotify wanted.
   static HELD: Cell<u64> = const { Cell::new(0) };
}

async fn discord_json(path: String) -> Result<Value, String> {
   let response = discord::get(path)
      .await
      .map_err(|err| err.name().to_owned())?;
   if !(200..300).contains(&response.status) {
      return Err(format!("HTTP {}", response.status));
   }
   Value::parse(&response.body).ok_or_else(|| "not JSON".to_owned())
}

/// The song in the player, `None` while nothing plays or no account is
/// linked. A local file has no ids.
pub async fn track() -> Result<Option<Track>, String> {
   if now() < HELD.get() {
      return Err("Spotify asked to wait".to_owned());
   }
   let accounts = discord_json("/users/@me/connections".to_owned()).await?;
   let linked = accounts.items().into_iter().find(|account| {
      text(account, "type").as_deref() == Some("spotify")
         && account.get("revoked").and_then(|revoked| revoked.boolean()) != Some(true)
   });
   let Some(account) = linked.and_then(|account| text(&account, "id")) else {
      return Ok(None);
   };
   let answer = discord_json(format!(
      "/users/@me/connections/spotify/{account}/access-token"
   ))
   .await?;
   let token = text(&answer, "access_token").ok_or("no access token")?;
   let response = fetch(Request {
      method:  Method::Get,
      url:     PLAYER.to_owned(),
      headers: vec![("Authorization".to_owned(), format!("Bearer {token}"))],
      body:    None,
   })
   .await
   .map_err(String::from)?;
   match response.status {
      200..300 => {},
      429 => {
         let wait = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
            .and_then(|(_, seconds)| seconds.trim().parse::<u64>().ok())
            .unwrap_or(WAIT_SECONDS);
         HELD.set(now().saturating_add(wait.saturating_mul(1000)));
         return Err("HTTP 429".to_owned());
      },
      status => return Err(format!("HTTP {status}")),
   }
   Ok(std::str::from_utf8(&response.body)
      .ok()
      .and_then(Value::parse)
      .as_ref()
      .and_then(playing))
}

fn playing(player: &Value) -> Option<Track> {
   if player.get("is_playing").and_then(|on| on.boolean()) != Some(true) {
      return None;
   }
   let item = player
      .get("item")
      .filter(|item| text(item, "type").as_deref() == Some("track"))?;
   Some(Track {
      id:     text(&item, "id"),
      album:  item.get("album").and_then(|album| text(&album, "id")),
      artist: item
         .get("artists")
         .and_then(|artists| text(artists.items().first()?, "id")),
   })
}
