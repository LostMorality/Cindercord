use std::cell::RefCell;

use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      RequestError,
      Response,
      Route,
      get,
   },
   discord_write::intercept_responses,
   entities::Body,
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      Field,
      FieldKind,
      define_page,
   },
};
use sunbird_sdk::Api;

/// Discord has refused search pages past this offset.
const MAX_OFFSET: u64 = 5000;
const DEFAULT_LIMIT: u64 = 25;

const ABOUT_TITLE: &str =
   "This fix isn't perfect, so you may have to reload the search bar to fix issues.";
const ABOUT: &str =
   "Discord only allows a max offset of 5000 (this is what causes the magnifying glass error). \
    This means that you can only see precisely 5000 messages into the past, and 5000 messages \
    into the future (when sorting by old). This plugin just jumps to the opposite sorting method \
    to try get around Discord's restriction, but if there is a large search result, and you try \
    to view a message that is unobtainable with both methods of sorting, the plugin will simply \
    show offset 0 (either newest or oldest message depending on the sorting method).";

thread_local! {
   static INTERCEPTOR: RefCell<Option<Interceptor>> = const { RefCell::new(None) };
}

fn request_error(err: RequestError) -> &'static str {
   match err {
      RequestError::NoSessionYet => "not signed in yet",
      RequestError::BadPath => "bad request path",
      RequestError::Network => "network error",
   }
}

fn encode(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   for byte in text.bytes() {
      if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
         out.push(char::from(byte));
      } else {
         out.push_str(&format!("%{byte:02X}"));
      }
   }
   out
}

/// `request`'s path with its query rebuilt, `sort_order` and `offset` replaced.
fn path_with(request: &Request, sort_order: &str, offset: u64) -> String {
   let base = request.path.split('?').next().unwrap_or(&request.path);
   let mut pairs: Vec<String> = request
      .query
      .iter()
      .filter(|(key, _)| key != "sort_order" && key != "offset")
      .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
      .collect();
   pairs.push(format!("sort_order={sort_order}"));
   if offset > 0 {
      pairs.push(format!("offset={offset}"));
   }
   format!("{base}?{}", pairs.join("&"))
}

fn query_value<'a>(request: &'a Request, key: &str) -> Option<&'a str> {
   request
      .query
      .iter()
      .find(|(name, _)| name == key)
      .map(|(_, value)| value.as_str())
}

async fn fetch(path: &str) -> Result<Response, String> {
   let response = get(path.to_owned()).await.map_err(|err| request_error(err).to_owned())?;
   if (200..300).contains(&response.status) {
      Ok(response)
   } else {
      Err(format!("Discord returned HTTP {}", response.status))
   }
}

/// Picks the results of the page the client asked for out of `flipped`, a page fetched in the
/// opposite order at `mirrored`, and puts them back in the order the client asked for.
fn reorder(flipped: &str, total: u64, offset: u64, limit: u64, mirrored: u64) -> Option<String> {
   let json = Value::parse(flipped)?;
   let items = json.get("messages")?.items();
   let end = offset.saturating_add(limit).min(total);
   let mut picked = Vec::new();
   for index in offset..end {
      let Some(position) = (total - 1 - index).checked_sub(mirrored) else {
         continue;
      };
      if let Some(item) = usize::try_from(position).ok().and_then(|p| items.get(p)) {
         picked.push(item.to_text());
      }
   }
   if !json.set("messages", &format!("[{}]", picked.join(","))) {
      return None;
   }
   Some(json.to_text())
}

async fn refetch(request: &Request) -> Result<Response, String> {
   let offset = query_value(request, "offset")
      .and_then(|text| text.parse::<u64>().ok())
      .unwrap_or(0);
   let limit = query_value(request, "limit")
      .and_then(|text| text.parse::<u64>().ok())
      .filter(|limit| *limit > 0)
      .unwrap_or(DEFAULT_LIMIT);
   let flipped_order = match query_value(request, "sort_order") {
      Some("asc") => "desc",
      _ => "asc",
   };

   let first = fetch(&path_with(request, flipped_order, 0)).await?;
   let total = Value::parse(&first.body)
      .and_then(|json| json.get("total_results"))
      .and_then(|value| value.unsigned())
      .unwrap_or(0);
   if total == 0 || offset >= total {
      return Ok(first);
   }

   let mirrored = total.saturating_sub(offset.saturating_add(limit));
   if mirrored > MAX_OFFSET {
      // Out of reach from both ends: show the first page of the other order, as Equicord does.
      return Ok(first);
   }
   let page = if mirrored == 0 {
      first
   } else {
      fetch(&path_with(request, flipped_order, mirrored)).await?
   };
   match reorder(&page.body, total, offset, limit, mirrored) {
      Some(body) => Ok(Response {
         status: page.status,
         body,
      }),
      None => Ok(page),
   }
}

struct SearchFix;

#[sunbird_sdk::plugin(
   grants: [discord_write],
   description: "Fixes the annoying \"We dropped the magnifying glass!\" error.",
   version: "1.0.2",
   min_sunbird: "2026.12.19.2012",
   author: "Cindercord",
)]
impl Plugin for SearchFix {
   async fn init() -> Result<(), String> {
      define_page(&[Field {
         key:         "about".to_owned(),
         title:       ABOUT_TITLE.to_owned(),
         description: Some(ABOUT.to_owned()),
         kind:        FieldKind::Notice(false),
      }]);
      let interceptor = intercept_responses(0, &Route {
         method:   Some(Method::Get),
         endpoint: Api::Search.into(),
      });
      INTERCEPTOR.set(Some(interceptor));
      Ok(())
   }

   async fn discord_rewrite_response(
      _tag: u32,
      request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      let offset = query_value(&request, "offset")?.parse::<u64>().ok()?;
      if offset <= MAX_OFFSET || ((200..300).contains(&status) && !body.messages().is_empty()) {
         return None;
      }
      match refetch(&request).await {
         Ok(response) => Some(response),
         Err(reason) => {
            write(Level::Warn, &format!("search page at offset {offset}: {reason}"));
            None
         },
      }
   }
}
