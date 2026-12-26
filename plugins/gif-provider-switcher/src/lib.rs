use std::{
   cell::RefCell,
   collections::VecDeque,
   future::{
      Future,
      poll_fn,
   },
   pin::pin,
   task::Poll,
};

use exports::sunbird::plugin::{
   discord_write_handler,
   ui_handler,
};
use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Response,
      Route,
   },
   discord_write::{
      intercept_requests,
      intercept_responses,
   },
   entities::Body,
   host::{
      defer,
      running_on,
   },
   http::{
      Method as HttpMethod,
      Request as HttpRequest,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   settings,
   storage,
   surfaces::{
      Listener,
      call,
      listen,
   },
   tweaks::{
      Held,
      take,
   },
   types::{
      Place,
      Platform,
   },
   ui::{
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      Toggle,
      mount,
   },
};
use sunbird_sdk::{
   DecorationPart,
   DecorationParts,
   DecorationsKind,
   DecorationsOp,
   Pin,
   PinPlace,
   Slot,
   Surface,
   Tweak,
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Provider {
   #[choice(value = "tenor", label = "Tenor")]
   Tenor,
   #[choice(value = "giphy", label = "Giphy")]
   Giphy,
   #[choice(value = "klipy", label = "Klipy")]
   Klipy,
}

impl Provider {
   const ALL: [Self; 3] = [Self::Tenor, Self::Giphy, Self::Klipy];

   const fn name(self) -> &'static str {
      match self {
         Self::Tenor => "Tenor",
         Self::Giphy => "Giphy",
         Self::Klipy => "Klipy",
      }
   }

   const fn host(self) -> &'static str {
      match self {
         Self::Tenor => "tenor.com",
         Self::Giphy => "giphy.com",
         Self::Klipy => "klipy.com",
      }
   }

   /// The label in the corner of each of its GIFs, like Equicord's `Badge`.
   fn badge(self) -> Option<Listener> {
      let badge = Pin {
         on: "gif-result",
         hosts: &[self.host()],
         place: PinPlace::Over,
         inset: [None, None, Some(6.0), Some(6.0)],
         padding: [0.0, 8.0],
         radius: 8.0,
         text: Some(&self.name().to_uppercase()),
         weight: Some(700.0),
         color: Some("#ffffff"),
         background: Some("#5865f2"),
         ..Pin::default()
      };
      listen(
         Hook::Badge.into(),
         Surface::Decorations.name(),
         DecorationsKind::Pin.name(),
         &badge.json(),
      )
      .inspect_err(|err| write(Level::Info, &format!("no labels on GIFs: {}", err.name())))
      .ok()
   }

   /// Every provider the user picked, never none.
   fn selected() -> Vec<Self> {
      let picked = Options::load().provider;
      if picked.is_empty() { vec![Self::Tenor] } else { picked }
   }

   /// The one that suggests searches and categories, and that the search box
   /// names.
   fn primary(picked: &[Self]) -> Self {
      picked
         .iter()
         .copied()
         .find(|provider| *provider != Self::Klipy)
         .unwrap_or(Self::Klipy)
   }

   /// Saves `picked`, which then comes back as a changed setting.
   fn save(picked: &[Self]) {
      let values = picked.iter().map(|provider| provider.as_str().to_owned()).collect::<Vec<_>>();
      if !settings::set_list(PROVIDER, &values) {
         write(Level::Warn, "gif provider: not saved");
      }
   }

   /// The tweak that names this provider in the search box, Klipy's own line
   /// needing none.
   const fn label(self) -> Option<Tweak> {
      match self {
         Self::Tenor => Some(Tweak::GifSearchTenor),
         Self::Giphy => Some(Tweak::GifSearchGiphy),
         Self::Klipy => None,
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(key = "provider", title = "Providers", default = vec![Provider::Tenor])]
   provider: Vec<Provider>,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Gifs,
   Select,
   Menu,
   Tenor,
   Giphy,
   Klipy,
   /// The dropdown's row that counts the providers.
   Count,
   Share,
   Badge,
}

impl Hook {
   const fn row(provider: Provider) -> Self {
      match provider {
         Provider::Tenor => Self::Tenor,
         Provider::Giphy => Self::Giphy,
         Provider::Klipy => Self::Klipy,
      }
   }

   const fn provider(self) -> Option<Provider> {
      match self {
         Self::Tenor => Some(Provider::Tenor),
         Self::Giphy => Some(Provider::Giphy),
         Self::Klipy => Some(Provider::Klipy),
         Self::Gifs | Self::Select | Self::Menu | Self::Count | Self::Share | Self::Badge => None,
      }
   }
}

/// A provider whose results replace Discord's.
#[derive(Clone, Copy)]
enum External {
   Tenor,
   Giphy,
}

impl External {
   const fn of(provider: Provider) -> Option<Self> {
      match provider {
         Provider::Tenor => Some(Self::Tenor),
         Provider::Giphy => Some(Self::Giphy),
         Provider::Klipy => None,
      }
   }

   /// What its GIFs' ids start with, so a sent one is told from the others.
   const fn prefix(self) -> &'static str {
      match self {
         Self::Tenor => "tenor:",
         Self::Giphy => "giphy:",
      }
   }
}

#[derive(sunbird_sdk::ToJson)]
struct Gif {
   id:      String,
   title:   String,
   url:     String,
   src:     String,
   gif_src: String,
   width:   u32,
   height:  u32,
   preview: String,
}

#[derive(sunbird_sdk::ToJson)]
struct Category {
   name: String,
   src:  String,
}

const TENOR_KEY: &str = "3Z0688EVWYKH";
const GIPHY_KEY: &str = "Gc7131jiJuvI7IdN0HZ1D7nh0ow5BU6g";
const PAGE: usize = 50;
/// What Discord's own search returns, since the picker never asks for more.
const LIMIT: usize = 50;
const SUGGESTIONS: usize = 5;
const PROVIDER: &str = "provider";
/// Where earlier versions, which had one provider at a time, kept it.
const PICKED: &str = "picked";

/// The provider dropdown, its rows in `Provider::ALL` order, the row that
/// counts them while several are picked, and the mount that keeps it drawn.
struct Menu {
   node:     Node,
   /// Whether the client draws a select that takes several picks.
   open:     bool,
   rows:     Vec<Node>,
   count:    Node,
   counted:  bool,
   _mounted: Mounted,
}

thread_local! {
   /// The provider the search box names and the hold doing it.
   static LABEL: RefCell<Option<(Provider, Option<Held>)>> = const { RefCell::new(None) };
   static INTERCEPTORS: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
   static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
   /// The providers in use, kept when the last one is unticked.
   static USED: RefCell<Vec<Provider>> = const { RefCell::new(Vec::new()) };
   /// The id and search of each sent Tenor GIF still to be reported to Tenor.
   static SHARES: RefCell<VecDeque<(String, String)>> = const { RefCell::new(VecDeque::new()) };
   static BADGES: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   /// Discord's language, from its last GIF request.
   static LOCALE: RefCell<String> = RefCell::new("en-US".to_owned());
}

/// Whether the client draws a select that stays open for several picks.
fn stays_open() -> bool {
   call(
      Surface::Decorations.name(),
      DecorationsOp::Supports.name(),
      "{}",
   )
   .is_ok_and(|parts| DecorationParts::new(parts).has(DecorationPart::GifMultiSelect))
}

/// The dropdown's button, which the picker draws as a select over the rows,
/// saying the label where it takes several picks.
fn menu_button(picked: &[Provider], open: bool) -> Component {
   Component::Button(Button {
      label:    match picked {
         _ if !open => "GIF provider".to_owned(),
         [one] => one.name().to_owned(),
         several => format!("{} providers", several.len()),
      },
      icon:     None,
      style:    if open {
         ButtonStyle::Secondary
      } else {
         ButtonStyle::Icon
      },
      active:   false,
      disabled: false,
   })
}

/// A provider's row in the select that stays `open`. Discord's own marks one row alone, so with several
/// picked it marks their count and each of them carries its own tick.
fn toggle(picked: &[Provider], provider: Provider, open: bool) -> Component {
   let on = picked.contains(&provider);
   let several = !open && picked.len() > 1;
   Component::Toggle(Toggle {
      label: if on && several {
         format!("{} \u{2713}", provider.name())
      } else {
         provider.name().to_owned()
      },
      on:    on && !several,
   })
}

fn count_row(picked: &[Provider]) -> Component {
   Component::Toggle(Toggle {
      label: format!("{} providers", picked.len()),
      on:    true,
   })
}

/// Renames the picker's "Search Klipy" line after `provider`, like the
/// original's placeholder. Builds without the line's hook keep Klipy's name.
fn label(provider: Provider) {
   if !matches!(running_on(), Platform::Windows | Platform::Linux | Platform::Macos) {
      return;
   }
   LABEL.with_borrow_mut(|held| {
      if held.as_ref().is_some_and(|(shown, _)| *shown == provider) {
         return;
      }
      // The old hold goes first, so the new one is the only one left.
      *held = None;
      let hold = provider.label().and_then(|tweak| {
         take(tweak.name())
            .map_err(|err| {
               write(
                  Level::Info,
                  &format!("the GIF search box keeps saying Klipy: {}", err.name()),
               );
            })
            .ok()
      });
      *held = Some((provider, hold));
   });
}

fn redraw(picked: &[Provider]) {
   MENU.with_borrow_mut(|menu| {
      if let Some(menu) = menu {
         let several = !menu.open && picked.len() > 1;
         if several != menu.counted {
            if several {
               menu.node.insert(&menu.count, None);
            } else {
               menu.node.remove(&menu.count);
            }
            menu.counted = several;
         }
         for (row, provider) in menu.rows.iter().zip(Provider::ALL) {
            let _ = row.update(&toggle(picked, provider, menu.open));
         }
         if several {
            let _ = menu.count.update(&count_row(picked));
         }
         if menu.open {
            let _ = menu.node.update(&menu_button(picked, true));
         }
      }
   });
}

/// Shows `picked` in the picker's dropdown and search box.
fn apply(picked: Vec<Provider>) {
   redraw(&picked);
   label(Provider::primary(&picked));
   USED.set(picked);
}

/// Takes over the one provider an earlier version saved.
fn migrate() {
   let stored = storage::get(PICKED);
   settings::define(&[settings::Spec {
      key:         PROVIDER.to_owned(),
      title:       String::new(),
      description: None,
      kind:        settings::Kind::Select(settings::Select {
         options: Provider::choices(),
         default: String::new(),
      }),
   }]);
   let old = match settings::get(PROVIDER) {
      settings::Value::Text(value) => value.parse::<Provider>().ok(),
      _ => None,
   };
   Options::define();
   let old = Provider::ALL
      .into_iter()
      .find(|provider| stored.as_deref() == Some(&format!("\"{}\"", provider.name())))
      .or(old);
   if let Some(old) = old {
      Provider::save(&[old]);
   }
   if stored.is_some() {
      storage::delete(PICKED);
   }
}

/// Runs both at once, so the slower one alone sets the wait.
async fn both<A, B>(first: impl Future<Output = A>, second: impl Future<Output = B>) -> (A, B) {
   let (mut first, mut second) = (pin!(first), pin!(second));
   let (mut one, mut two) = (None, None);
   poll_fn(|cx| {
      if one.is_none()
         && let Poll::Ready(done) = first.as_mut().poll(cx)
      {
         one = Some(done);
      }
      if two.is_none()
         && let Poll::Ready(done) = second.as_mut().poll(cx)
      {
         two = Some(done);
      }
      match (one.take(), two.take()) {
         (Some(one), Some(two)) => Poll::Ready((one, two)),
         (left, right) => {
            (one, two) = (left, right);
            Poll::Pending
         },
      }
   })
   .await
}

/// The parts of Discord's GIF request a provider needs.
struct Query {
   q:      String,
   limit:  Option<usize>,
   format: String,
   locale: String,
}

impl Query {
   fn of(request: &Request) -> Self {
      let get = |key: &str| {
         request
            .query
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
      };
      let locale = get("locale").unwrap_or_else(|| "en-US".to_owned());
      LOCALE.set(locale.clone());
      Self {
         q:      get("q").unwrap_or_default(),
         limit:  get("limit").and_then(|limit| limit.parse().ok()),
         format: get("media_format").unwrap_or_else(|| "mp4".to_owned()),
         locale,
      }
   }
}

enum Kind {
   Search,
   Suggest,
   Trending,
   TrendingGifs,
}

impl Kind {
   fn of(path: &str) -> Option<Self> {
      let path = path.split('?').next().unwrap_or(path);
      match path.trim_end_matches('/') {
         "/gifs/search" => Some(Self::Search),
         "/gifs/suggest" => Some(Self::Suggest),
         "/gifs/trending" => Some(Self::Trending),
         "/gifs/trending-gifs" => Some(Self::TrendingGifs),
         _ => None,
      }
   }
}

fn encode(text: &str) -> String {
   const HEX: &[u8; 16] = b"0123456789ABCDEF";
   let mut out = String::with_capacity(text.len());
   for byte in text.bytes() {
      if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
         out.push(char::from(byte));
      } else {
         out.push('%');
         out.push(char::from(HEX[usize::from(byte >> 4)]));
         out.push(char::from(HEX[usize::from(byte & 15)]));
      }
   }
   out
}

async fn fetch(url: String) -> Result<Value, String> {
   let response = sunbird::plugin::http::fetch(HttpRequest {
      method: HttpMethod::Get,
      url,
      headers: vec![],
      body: None,
   })
   .await
   .map_err(|err| format!("{err:?}"))?;
   if !(200..300).contains(&response.status) {
      return Err(format!("status {}", response.status));
   }
   let text = String::from_utf8(response.body).map_err(|err| err.to_string())?;
   Value::parse(&text).ok_or_else(|| "unparseable body".to_owned())
}

fn walk(value: &Value, path: &[&str]) -> Option<Value> {
   let (first, rest) = path.split_first()?;
   let mut at = value.get(first)?;
   for key in rest {
      at = at.get(key)?;
   }
   Some(at)
}

fn text(value: &Value, path: &[&str]) -> Option<String> {
   walk(value, path)?.text().filter(|text| !text.is_empty())
}

fn dimension(value: Option<Value>) -> u32 {
   value
      .and_then(|value| value.unsigned().or_else(|| value.text()?.parse().ok()))
      .and_then(|value| u32::try_from(value).ok())
      .unwrap_or(0)
}

fn push_unique(gifs: &mut Vec<Gif>, page: Vec<Gif>) -> usize {
   let before = gifs.len();
   for gif in page {
      if !gifs.iter().any(|seen| seen.id == gif.id) {
         gifs.push(gif);
      }
   }
   gifs.len() - before
}

mod tenor {
   use super::{
      Category,
      Gif,
      PAGE,
      Query,
      SUGGESTIONS,
      TENOR_KEY,
      Value,
      dimension,
      encode,
      fetch,
      push_unique,
      text,
   };

   fn url(path: &str, query: &Query, params: &str) -> String {
      let locale = query.locale.replace('-', "_").to_ascii_lowercase();
      format!(
         "https://api.tenor.com/v1{path}?key={TENOR_KEY}&locale={}{params}",
         encode(&locale)
      )
   }

   /// Tenor v1 names most formats like Discord does, but has `webp` without
   /// `tinywebp`.
   fn gif(item: &Value, format: &str) -> Option<Gif> {
      let media = item.get("media")?.items().into_iter().next()?;
      let gif = media.get("gif")?;
      let family = if format.contains("webp") {
         ["webp", "tinygif", "gif"]
      } else if format.contains("gif") {
         ["tinygif", "gif", "webp"]
      } else {
         ["tinymp4", "mp4", "tinygif"]
      };
      let chosen = std::iter::once(format)
         .chain(family)
         .into_iter()
         .find_map(|name| {
            media
               .get(name)
               .filter(|entry| text(entry, &["url"]).is_some())
         })?;
      let dims = chosen
         .get("dims")
         .map(|dims| dims.items())
         .unwrap_or_default();
      let mut dims = dims.into_iter();
      Some(Gif {
         id:      text(item, &["id"])?,
         title:   text(item, &["title"])
            .or_else(|| text(item, &["h1_title"]))
            .unwrap_or_default(),
         url:     text(item, &["itemurl"]).unwrap_or_default(),
         src:     text(&chosen, &["url"])?,
         gif_src: text(&gif, &["url"])?,
         width:   dimension(dims.next()),
         height:  dimension(dims.next()),
         preview: text(&chosen, &["preview"]).unwrap_or_default(),
      })
   }

   async fn pages(path: &str, query: &Query, base: &str, limit: usize) -> Result<Vec<Gif>, String> {
      let mut gifs = Vec::new();
      let mut pos = String::new();
      while gifs.len() < limit {
         let size = (limit - gifs.len()).min(PAGE);
         let mut params = format!("{base}&limit={size}");
         if !pos.is_empty() {
            params.push_str("&pos=");
            params.push_str(&encode(&pos));
         }
         let body = fetch(url(path, query, &params)).await?;
         let page = body
            .get("results")
            .map(|results| results.items())
            .unwrap_or_default()
            .iter()
            .filter_map(|item| gif(item, &query.format))
            .collect::<Vec<_>>();
         if page.is_empty() || push_unique(&mut gifs, page) == 0 {
            break;
         }
         let next = text(&body, &["next"]).unwrap_or_default();
         if next.is_empty() || next == "0" || next == pos {
            break;
         }
         pos = next;
      }
      gifs.truncate(limit);
      Ok(gifs)
   }

   pub async fn search(query: &Query, limit: usize) -> Result<Vec<Gif>, String> {
      pages("/search", query, &format!("&q={}", encode(&query.q)), limit).await
   }

   pub async fn trending(query: &Query, limit: usize) -> Result<Vec<Gif>, String> {
      pages("/trending", query, "", limit).await
   }

   pub async fn suggest(query: &Query) -> Result<Vec<String>, String> {
      let params = format!("&q={}&limit={SUGGESTIONS}", encode(&query.q));
      let body = fetch(url("/search_suggestions", query, &params)).await?;
      Ok(body
         .get("results")
         .map(|results| results.items())
         .unwrap_or_default()
         .iter()
         .filter_map(Value::text)
         .collect())
   }

   /// Tells Tenor that GIF `id` was sent from a search for `query.q`.
   pub async fn share(id: &str, query: &Query) -> Result<(), String> {
      let params = format!("&id={}&q={}", encode(id), encode(&query.q));
      fetch(url("/registershare", query, &params)).await.map(drop)
   }

   pub async fn categories(query: &Query) -> Result<Vec<Category>, String> {
      let body = fetch(url("/categories", query, "&type=featured")).await?;
      Ok(body
         .get("tags")
         .map(|tags| tags.items())
         .unwrap_or_default()
         .iter()
         .filter_map(|tag| {
            Some(Category {
               name: text(tag, &["searchterm"])?,
               src:  text(tag, &["image"])?,
            })
         })
         .collect())
   }
}

mod giphy {
   use super::{
      Category,
      GIPHY_KEY,
      Gif,
      PAGE,
      Query,
      SUGGESTIONS,
      Value,
      dimension,
      encode,
      fetch,
      push_unique,
      text,
      walk,
   };

   fn url(path: &str, query: &Query, params: &str) -> String {
      let locale = query.locale.as_str();
      let lang = if matches!(locale, "zh-CN" | "zh-TW") {
         locale
      } else {
         locale.split('-').next().unwrap_or("en")
      };
      format!(
         "https://api.giphy.com/v1{path}?api_key={GIPHY_KEY}&lang={}{params}",
         encode(lang)
      )
   }

   fn gif(item: &Value, format: &str) -> Option<Gif> {
      let original = text(item, &["images", "original", "url"])?;
      let sized = walk(item, &["images", "fixed_height"])?;
      let key = if format.contains("webp") {
         "webp"
      } else if format.contains("gif") {
         "url"
      } else {
         "mp4"
      };
      let src = text(&sized, &[key]).or_else(|| text(&sized, &["url"]))?;
      Some(Gif {
         id: text(item, &["id"])?,
         title: text(item, &["title"]).unwrap_or_default(),
         url: text(item, &["url"]).unwrap_or_default(),
         src,
         gif_src: original.clone(),
         width: dimension(sized.get("width")),
         height: dimension(sized.get("height")),
         preview: text(item, &["images", "fixed_height_still", "url"]).unwrap_or(original),
      })
   }

   async fn pages(path: &str, query: &Query, base: &str, limit: usize) -> Result<Vec<Gif>, String> {
      let mut gifs = Vec::new();
      let mut offset = 0;
      while gifs.len() < limit {
         let size = (limit - gifs.len()).min(PAGE);
         let params = format!("{base}&limit={size}&offset={offset}");
         let body = fetch(url(path, query, &params)).await?;
         let items = body
            .get("data")
            .map(|data| data.items())
            .unwrap_or_default();
         offset += items.len();
         let page = items
            .iter()
            .filter_map(|item| gif(item, &query.format))
            .collect::<Vec<_>>();
         if page.is_empty() || push_unique(&mut gifs, page) == 0 {
            break;
         }
      }
      gifs.truncate(limit);
      Ok(gifs)
   }

   pub async fn search(query: &Query, limit: usize) -> Result<Vec<Gif>, String> {
      pages(
         "/gifs/search",
         query,
         &format!("&q={}", encode(&query.q)),
         limit,
      )
      .await
   }

   pub async fn trending(query: &Query, limit: usize) -> Result<Vec<Gif>, String> {
      pages("/gifs/trending", query, "", limit).await
   }

   pub async fn suggest(query: &Query) -> Result<Vec<String>, String> {
      let params = format!("&q={}&limit={SUGGESTIONS}", encode(&query.q));
      let body = fetch(url("/gifs/search/tags", query, &params)).await?;
      Ok(body
         .get("data")
         .map(|data| data.items())
         .unwrap_or_default()
         .iter()
         .filter_map(|tag| text(tag, &["name"]))
         .collect())
   }

   pub async fn categories(query: &Query) -> Result<Vec<Category>, String> {
      let body = fetch(url("/gifs/categories", query, "")).await?;
      Ok(body
         .get("data")
         .map(|data| data.items())
         .unwrap_or_default()
         .iter()
         .filter_map(|category| {
            Some(Category {
               name: text(category, &["name"])?,
               src:  text(category, &["gif", "images", "fixed_height", "url"])?,
            })
         })
         .collect())
   }
}

fn values<T: ToJson>(items: &[T]) -> Vec<Value> {
   items
      .iter()
      .filter_map(|item| Value::parse(&item.to_json()))
      .collect()
}

async fn gifs(
   provider: External,
   search: bool,
   query: &Query,
   limit: usize,
) -> Result<Vec<Gif>, String> {
   match (provider, search) {
      (External::Tenor, true) => tenor::search(query, limit).await,
      (External::Tenor, false) => tenor::trending(query, limit).await,
      (External::Giphy, true) => giphy::search(query, limit).await,
      (External::Giphy, false) => giphy::trending(query, limit).await,
   }
}

/// A page of `provider`'s GIFs with its name in their ids, empty when it
/// can't be reached.
async fn page(
   provider: Option<External>,
   search: bool,
   query: &Query,
   limit: usize,
) -> std::vec::IntoIter<Value> {
   let Some(provider) = provider else {
      return Vec::new().into_iter();
   };
   let mut found = gifs(provider, search, query, limit).await.unwrap_or_else(|err| {
      write(Level::Warn, &format!("gif provider: {err}"));
      Vec::new()
   });
   for gif in &mut found {
      gif.id.insert_str(0, provider.prefix());
   }
   values(&found).into_iter()
}

/// The picked providers' GIFs, one of each in turn. Klipy's are in Discord's
/// own answer.
async fn mixed(
   picked: &[Provider],
   search: bool,
   query: &Query,
   klipy: Vec<Value>,
   limit: usize,
) -> Vec<Value> {
   let picks = |provider| picked.contains(&provider).then(|| External::of(provider)).flatten();
   let (tenor, giphy) = both(
      page(picks(Provider::Tenor), search, query, limit),
      page(picks(Provider::Giphy), search, query, limit),
   )
   .await;
   let klipy = if picked.contains(&Provider::Klipy) { klipy } else { Vec::new() };
   let mut pages = [tenor, giphy, klipy.into_iter()];
   let mut mixed = Vec::new();
   for _ in 0..limit {
      for page in &mut pages {
         mixed.extend(page.next());
      }
   }
   mixed
}

async fn trending(provider: External, query: &Query) -> Result<String, String> {
   let categories = match provider {
      External::Tenor => tenor::categories(query).await?,
      External::Giphy => giphy::categories(query).await?,
   };
   // The picker shows one trending GIF as the tile above the categories.
   let preview = gifs(provider, false, query, 1).await.unwrap_or_default();
   Ok(format!(
      r#"{{"categories":{},"gifs":{}}}"#,
      values(&categories).to_json(),
      values(&preview).to_json()
   ))
}

async fn replace(
   picked: &[Provider],
   provider: External,
   kind: Kind,
   query: &Query,
   klipy: Vec<Value>,
) -> Result<String, String> {
   Ok(match kind {
      Kind::Search | Kind::TrendingGifs => {
         let limit = query.limit.unwrap_or(LIMIT).min(LIMIT);
         let search = matches!(kind, Kind::Search);
         mixed(picked, search, query, klipy, limit).await.to_json()
      },
      Kind::Suggest => {
         match provider {
            External::Tenor => tenor::suggest(query).await?,
            External::Giphy => giphy::suggest(query).await?,
         }
         .to_json()
      },
      Kind::Trending => trending(provider, query).await?,
   })
}

struct GifProviderSwitcher;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [discord_write, http, surfaces],
   description: "Allows you to use Tenor or Giphy GIF search instead of Klipy",
   version: "0.5.0-cc.1",
   min_sunbird: "2026.12.19.2012",
   author: "MLB-11, Lunascape, V",
   tags: Hook,
)]
impl Plugin for GifProviderSwitcher {
   async fn init() -> Result<(), String> {
      let gifs = intercept_responses(Hook::Gifs.into(), &Route {
         method:   Some(Method::Get),
         endpoint: Endpoint::Path(Pattern {
            prefix: "/gifs/".to_owned(),
            suffix: None,
         }),
      });
      let select = intercept_requests(Hook::Select.into(), &Route {
         method:   Some(Method::Post),
         endpoint: Endpoint::Path(Pattern {
            prefix: "/gifs/select".to_owned(),
            suffix: None,
         }),
      });
      INTERCEPTORS.set(vec![gifs, select]);
      migrate();
      let picked = Provider::selected();
      USED.set(picked.clone());
      BADGES.set(Provider::ALL.into_iter().map_while(Provider::badge).collect());

      if matches!(
         running_on(),
         Platform::Windows | Platform::Linux | Platform::Macos
      ) {
         label(Provider::primary(&picked));
         let open = stays_open();
         let node = Node::create(Hook::Menu.into(), &menu_button(&picked, open))?;
         // The picker draws these as the button's dropdown.
         let mut rows = Vec::new();
         for provider in Provider::ALL {
            let row = Node::create(Hook::row(provider).into(), &toggle(&picked, provider, open))?;
            node.insert(&row, None);
            rows.push(row);
         }
         let count = Node::create(Hook::Count.into(), &count_row(&picked))?;
         let counted = !open && picked.len() > 1;
         if counted {
            node.insert(&count, None);
         }
         match mount(Slot::GifPicker.name(), &node) {
            Ok(mounted) => {
               MENU.set(Some(Menu {
                  node,
                  open,
                  rows,
                  count,
                  counted,
                  _mounted: mounted,
               }));
            },
            Err(err) => write(Level::Warn, &format!("no provider menu: {}", err.name())),
         }
      }
      Ok(())
   }

   fn discord_request(
      _tag: Hook,
      _request: Request,
      body: &Body,
   ) -> discord_write_handler::RequestVerdict {
      let sent = body.json();
      let field = |key: &str| sent.as_ref()?.get(key)?.text();
      let id = field("id").unwrap_or_default();
      let own = [External::Tenor, External::Giphy]
         .into_iter()
         .find_map(|provider| Some((provider, id.strip_prefix(provider.prefix())?)));
      // An id without a name is Klipy's, or one from before this plugin was on.
      let picked = Provider::selected();
      let (provider, id) = match (own, External::of(Provider::primary(&picked))) {
         (Some(own), _) => own,
         (None, Some(primary)) if !picked.contains(&Provider::Klipy) => (primary, id.as_str()),
         _ => return discord_write_handler::RequestVerdict::Keep,
      };
      // Giphy has nothing to tell of a sent GIF, and Discord doesn't know
      // other providers' ids.
      if matches!(provider, External::Tenor) && !id.is_empty() {
         let share = (id.to_owned(), field("q").unwrap_or_default());
         SHARES.with_borrow_mut(|shares| shares.push_back(share));
         defer(Hook::Share.into(), 0);
      }
      discord_write_handler::RequestVerdict::Drop
   }

   async fn discord_rewrite_response(
      _tag: Hook,
      request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      let picked = Provider::selected();
      let provider = External::of(Provider::primary(&picked))?;
      let kind = Kind::of(&request.path)?;
      let query = Query::of(&request);
      let klipy = if (200..300).contains(&status) && picked.contains(&Provider::Klipy) {
         body.json().map(|gifs| gifs.items()).unwrap_or_default()
      } else {
         Vec::new()
      };
      match replace(&picked, provider, kind, &query, klipy).await {
         Ok(body) => Some(Response { status: 200, body }),
         Err(err) => {
            write(Level::Warn, &format!("gif provider: {err}"));
            None
         },
      }
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      if options.provider.is_empty() {
         // The last one stays picked.
         Provider::save(&USED.with_borrow(Clone::clone));
         return;
      }
      apply(options.provider);
   }

   async fn deferred(tag: Hook, _id: u64) {
      if tag != Hook::Share {
         return;
      }
      let Some((id, q)) = SHARES.with_borrow_mut(VecDeque::pop_front) else {
         return;
      };
      let query = Query {
         q,
         limit: None,
         format: String::new(),
         locale: LOCALE.with_borrow(Clone::clone),
      };
      if let Err(err) = tenor::share(&id, &query).await {
         write(Level::Info, &format!("gif provider: {err}"));
      }
   }

   async fn ui_event(tag: Hook, event: ui_handler::Event, _place: Place) {
      let ui_handler::Event::Toggled(on) = event else {
         return;
      };
      if !on && !MENU.with_borrow(|menu| menu.as_ref().is_some_and(|menu| menu.open)) {
         return;
      }
      let picked = Provider::selected();
      let Some(provider) = tag.provider() else {
         redraw(&picked);
         return;
      };
      let mut next = picked.clone();
      match next.iter().position(|other| *other == provider) {
         Some(at) => {
            next.remove(at);
         },
         None => next.push(provider),
      }
      if next.is_empty() {
         redraw(&picked);
      } else {
         Provider::save(&next);
         apply(next);
      }
   }
}
