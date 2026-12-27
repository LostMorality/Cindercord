//! The shared time zones people set for themselves, kept on a server of the
//! original's authors.

use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird_sdk::ToastKind;

use crate::{
   FromJson,
   Options,
   ToJson,
   say,
   sunbird::plugin::{
      discord_write::authorize,
      host::current_user,
      http::{
         FetchError,
         Method,
         Request,
         Response,
         fetch,
      },
      json::Value,
      log::{
         Level,
         write,
      },
      storage,
   },
};

pub const URL: &str = "https://timezone.creations.works";
const CLIENT_ID: u64 = 1_377_021_506_810_417_173;
/// Where the login to the database is kept.
const LOGIN: &str = "login";
/// What the host says when the user closes the authorize screen, which needs
/// no answer.
const DECLINED: &str = "authorize: the user declined";

/// The cookies `url` signed the account in with.
#[derive(sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Login {
   user:   u64,
   url:    String,
   cookie: String,
}

thread_local! {
   static ZONES: RefCell<HashMap<u64, String>> = RefCell::new(HashMap::new());
}

pub fn zone(user: u64) -> Option<String> {
   ZONES.with_borrow(|zones| zones.get(&user).cloned())
}

pub fn keep(user: u64, zone: Option<String>) {
   ZONES.with_borrow_mut(|zones| {
      match zone {
         Some(zone) => zones.insert(user, zone),
         None => zones.remove(&user),
      }
   });
}

fn domain() -> String {
   let url = Options::load().database_url;
   if url.is_empty() { URL.to_owned() } else { url }
}

fn cookie(user: u64, url: &str) -> Option<String> {
   let login = Login::from_json(Value::parse(&storage::get(LOGIN)?)?)?;
   (login.user == user && login.url == url).then_some(login.cookie)
}

fn reason(err: FetchError) -> String {
   match err {
      FetchError::BadUrl => "bad address".to_owned(),
      FetchError::Timeout => "timed out".to_owned(),
      FetchError::TooLarge => "too large an answer".to_owned(),
      FetchError::Network(why) => why,
   }
}

async fn ask(
   method: Method,
   url: String,
   cookie: Option<String>,
   form: Option<String>,
) -> Result<Response, String> {
   let mut headers = vec![("Accept".to_owned(), "application/json".to_owned())];
   if let Some(cookie) = cookie {
      headers.push(("Cookie".to_owned(), cookie));
   }
   if form.is_some() {
      headers.push((
         "Content-Type".to_owned(),
         "application/x-www-form-urlencoded".to_owned(),
      ));
   }
   fetch(Request {
      method,
      url,
      headers,
      body: form.map(String::into_bytes),
   })
   .await
   .map_err(reason)
}

fn json(body: Vec<u8>) -> Option<Value> {
   Value::parse(&String::from_utf8(body).ok()?)
}

/// The answer when it is good, else what the server says went wrong.
fn good(answer: Response, or: &str) -> Result<Response, String> {
   if (200..300).contains(&answer.status) {
      return Ok(answer);
   }
   Err(
      json(answer.body)
         .and_then(|body| body.get("message")?.text())
         .unwrap_or_else(|| or.to_owned()),
   )
}

/// Reads everyone's time zone.
pub async fn load() -> bool {
   let answer = match ask(Method::Get, format!("{}/list", domain()), None, None).await {
      Ok(answer) => answer,
      Err(err) => {
         write(
            Level::Error,
            &format!("Failed to fetch timezones list: {err}"),
         );
         return false;
      },
   };
   if !(200..300).contains(&answer.status) {
      return false;
   }
   let Some(list) = json(answer.body) else {
      return false;
   };
   for (user, entry) in list.entries() {
      if let Ok(user) = user.parse() {
         keep(user, entry.get("timezone").and_then(|zone| zone.text()));
      }
   }
   true
}

/// The cookies of a `Set-Cookie` each, as a `Cookie` sends them.
fn cookies(headers: &[(String, String)]) -> String {
   headers
      .iter()
      .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
      .filter_map(|(_, value)| value.split(';').next())
      .map(str::trim)
      .collect::<Vec<_>>()
      .join("; ")
}

/// The login of `user`, after asking them on Discord's own authorize screen
/// when there is none that still works.
async fn sign_in(user: u64, url: &str) -> Result<String, String> {
   if let Some(cookie) = cookie(user, url) {
      let me = ask(Method::Get, format!("{url}/me"), Some(cookie.clone()), None).await;
      if me.is_ok_and(|me| (200..300).contains(&me.status)) {
         return Ok(cookie);
      }
   }
   let back = format!("{url}/auth/discord/callback");
   let location = authorize(CLIENT_ID, back.clone(), vec!["identify".to_owned()]).await?;
   // It holds a code that only the database is to see, for the account in
   // front.
   if !location.starts_with(&back) || current_user() != Some(user) {
      return Err("Authorization failed".to_owned());
   }
   let answer = good(
      ask(Method::Get, location, None, None)
         .await
         .map_err(|_| "Unexpected error during authorization".to_owned())?,
      "Authorization failed",
   )?;
   let cookie = cookies(&answer.headers);
   if cookie.is_empty() {
      return Err("Authorization failed".to_owned());
   }
   let login = Login {
      user,
      url: url.to_owned(),
      cookie: cookie.clone(),
   };
   if let Err(err) = storage::set(LOGIN, &login.to_json()) {
      write(Level::Warn, &format!("keeping the login: {}", err.name()));
   }
   say(ToastKind::Success, "Authorization successful!");
   Ok(cookie)
}

/// Sets the account's own time zone for everyone, and tells the user how that
/// went.
pub async fn set(user: u64, zone: &str) -> bool {
   let url = domain();
   let result = async {
      let cookie = sign_in(user, &url).await?;
      let form = format!("timezone={}", zone.replace('/', "%2F").replace('+', "%2B"));
      let answer = ask(Method::Post, format!("{url}/set"), Some(cookie), Some(form)).await?;
      good(answer, "Failed to set timezone")
   }
   .await;
   tell(result, "Timezone updated successfully!")
}

/// Takes the account's own time zone off the database.
pub async fn delete(user: u64) -> bool {
   let url = domain();
   let result = async {
      let cookie = sign_in(user, &url).await?;
      let answer = ask(Method::Delete, format!("{url}/delete"), Some(cookie), None).await?;
      good(answer, "Failed to delete timezone")
   }
   .await;
   tell(result, "Timezone deleted successfully!")
}

fn tell(result: Result<Response, String>, done: &str) -> bool {
   match &result {
      Ok(_) => say(ToastKind::Success, done),
      Err(why) if why == DECLINED => {},
      Err(why) => say(ToastKind::Critical, why),
   }
   result.is_ok()
}
