use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
   ops::Range,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   discord::get as discord_get,
   discord_write::authorize,
   host::{
      current_user,
      defer,
      now,
   },
   log::{
      Level,
      write,
   },
   settings::{
      Kind,
      Spec,
      SwitchSpec,
      Value as SettingValue,
      define as define_settings,
      get as get_setting,
   },
   storage,
   surfaces::{
      Listener,
      call as surface_call,
      listen,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Align,
      BoxStyle,
      Button,
      ButtonStyle,
      Choice as UiChoice,
      Component,
      Image,
      Input,
      InputStyle,
      Justify,
      Label,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      Space,
      Stack,
      Text,
      TextStyle,
      add_menu_action,
      add_profile_tab,
      choose,
      open_page,
      toast,
   },
};
use sunbird_sdk::{
   ProfileKind,
   ProfileOp,
   Surface,
};

const API: &str = "https://manti.vendicated.dev/api/reviewdb";
const CLIENT_ID: u64 = 915703782174752809;
const CLIENT_MOD: &str = "fairecord";
const PAGE_SIZE: u32 = 50;
const MAX_LENGTH: usize = 500;
const ERROR_COLOR: u32 = 0xF23F42;
const TAB_TAG: u32 = 0x1000;
const PROFILE_TAG: u32 = 0x1001;
const USER_MENU_TAG: u32 = 0x1002;
const GUILD_MENU_TAG: u32 = 0x1003;
const COUNT_TAG: u32 = 0x1004;
const PAGE_TAG: u32 = 0x1005;
/// The id of the row in a profile's More menu.
const OVERFLOW_ROW: &str = "rdb-reviews";
const BUTTON: &str = "user-reviews";
/// `Relationship::type` of a blocked user.
const BLOCKED: u64 = 2;
/// How long the list of blocked users is used again.
const BLOCKS_KEPT_MS: u64 = 60_000;

#[derive(sunbird_sdk::FromJson, Clone, Debug)]
struct Sender {
   #[json(rename = "discordID")]
   discord_id:    String,
   username:      String,
   #[json(rename = "profilePhoto")]
   profile_photo: Option<String>,
   #[json(default)]
   badges:        Vec<Badge>,
}

#[derive(sunbird_sdk::FromJson, Clone, Debug)]
struct Badge {
   name: String,
   #[json(default)]
   icon: Option<String>,
}

#[derive(sunbird_sdk::FromJson, Clone, Debug)]
struct Review {
   id:        u64,
   sender:    Sender,
   comment:   String,
   #[json(rename = "type")]
   #[json(default)]
   type_:     u32,
   #[json(default)]
   score:     f64,
   timestamp: u64,
}

#[derive(sunbird_sdk::FromJson, Debug)]
struct ReviewsPage {
   reviews:       Vec<Review>,
   #[json(rename = "reviewCount")]
   review_count:  Option<u32>,
   #[json(rename = "hasNextPage")]
   has_next_page: Option<bool>,
}

#[derive(sunbird_sdk::FromJson, Default, Debug)]
struct MeReply {
   #[json(rename = "lastReviewID")]
   last_review_id: Option<u64>,
   #[json(default)]
   notification:   Option<ReviewNotice>,
}

#[derive(sunbird_sdk::FromJson, Debug)]
struct ReviewNotice {
   id:      u64,
   title:   String,
   content: String,
}

#[derive(sunbird_sdk::FromJson, Default, Debug)]
struct RatingReply {
   #[json(default)]
   rating: Option<f64>,
}

#[derive(sunbird_sdk::FromJson, Default, Debug)]
struct VotesReply {
   #[json(default)]
   votes: Vec<Vote>,
}

#[derive(sunbird_sdk::FromJson, Debug)]
struct Vote {
   #[json(rename = "reviewID")]
   review_id_a: Option<u64>,
   #[json(rename = "reviewId")]
   review_id_b: Option<u64>,
   #[json(rename = "isUpvote")]
   is_upvote:   bool,
}

#[derive(sunbird_sdk::FromJson, Default, Debug)]
struct Reply {
   #[json(default)]
   message: Option<String>,
}

#[derive(sunbird_sdk::FromJson, Default, Debug)]
struct BlocksReply {
   #[json(default)]
   users: Vec<Sender>,
}

#[derive(sunbird_sdk::ToJson)]
struct CommentBody {
   token:   String,
   comment: String,
}

#[derive(sunbird_sdk::ToJson)]
struct VoteBody {
   token:     String,
   #[json(rename = "isUpvote")]
   is_upvote: bool,
}

#[derive(sunbird_sdk::ToJson)]
struct EmptyBody {
   token: String,
}

#[derive(sunbird_sdk::ToJson)]
struct ReviewIdBody {
   token:    String,
   reviewid: u64,
}

#[derive(sunbird_sdk::ToJson)]
struct ActionBody {
   token:      String,
   action:     String,
   #[json(rename = "discordId")]
   discord_id: String,
}

#[derive(Default)]
struct Notice {
   text:  String,
   error: bool,
}

#[derive(Default)]
struct Known {
   page:       Option<ReviewsPage>,
   rating:     Option<f64>,
   votes:      Option<HashMap<u64, bool>>,
   offset:     u32,
   notice:     Option<Notice>,
   load_error: Option<String>,
   name:       Option<String>,
   server:     bool,
   loaded:     bool,
   ui:         Option<ProfileUi>,
   tags:       Range<u32>,
}

struct ProfileUi {
   root:     Node,
   #[expect(dead_code)]
   mounted:  Mounted,
   children: Vec<Node>,
}

#[derive(Clone)]
enum Action {
   Vote(u64, Review, bool),
   Delete(u64, Review),
   Report(u64, Review),
   Block(u64, Review),
   Page(u64, u32),
   Send(u64),
   Login(u64),
}

thread_local! {
   static BLOCKS: RefCell<Option<(Option<u64>, u64, HashSet<String>)>> = const { RefCell::new(None) };
   static PROFILES: RefCell<HashMap<u64, Known>> = RefCell::new(HashMap::new());
   static TAGS: RefCell<HashMap<u32, Action>> = RefCell::new(HashMap::new());
   static TAB: RefCell<Option<sunbird::plugin::ui::ProfileTab>> = const { RefCell::new(None) };
   /// The `profile` surface's buttons and pressed hooks, and the View Reviews
   /// menu rows.
   static HOOKS: RefCell<(Vec<Listener>, Vec<sunbird::plugin::ui::Action>)> =
      const { RefCell::new((Vec::new(), Vec::new())) };
   static DRAFTS: RefCell<HashMap<u64, String>> = RefCell::new(HashMap::new());
   /// The reviews open on a page of their own (no profile tab): whose, and
   /// the page's node.
   static PAGE: RefCell<Option<(u64, Node)>> = const { RefCell::new(None) };
   static NEXT_TAG: RefCell<u32> = const { RefCell::new(0x2000) };
   static LOGINS: RefCell<u64> = const { RefCell::new(0) };
}

fn next_tag() -> u32 {
   NEXT_TAG.with_borrow_mut(|tag| {
      let out = *tag;
      *tag += 1;
      out
   })
}

fn register(action: Action) -> u32 {
   let tag = next_tag();
   TAGS.with_borrow_mut(|tags| {
      tags.insert(tag, action);
   });
   tag
}

fn revoke(range: &Range<u32>) {
   TAGS.with_borrow_mut(|tags| tags.retain(|tag, _| !range.contains(tag)));
}

fn forget_login() {
   update_settings();
   LOGINS.with_borrow_mut(|logins| *logins += 1);
   PROFILES.with_borrow_mut(|profiles| {
      for known in profiles.values_mut() {
         known.page = None;
         known.rating = None;
         known.votes = None;
         known.loaded = false;
      }
   });
}

fn token() -> String {
   let stored = storage::get("token")
      .and_then(|json| String::parse(&json))
      .unwrap_or_default();
   if !stored.is_empty() {
      return stored;
   }
   if storage::get("ignorePastedToken").is_some() {
      return String::new();
   }
   match get_setting("token") {
      SettingValue::Text(text) => text.trim().to_owned(),
      _ => String::new(),
   }
}

fn set_storage_token(token: &str) {
   let json = token.to_json();
   let _ = storage::set("token", &json);
}

fn settings_flag(key: &str) -> bool {
   match get_setting(key) {
      SettingValue::Switch(on) => on,
      _ => false,
   }
}

/// `success === false && message === "Invalid Token"` logs out and rethrows,
/// like the JS.
async fn call<T: FromJson + std::fmt::Debug>(
   path: &str,
   method: sunbird::plugin::http::Method,
   body: Option<&str>,
) -> Result<T, String> {
   let auth = token();
   let mut headers = vec![("Accept".to_owned(), "application/json".to_owned())];
   if !auth.is_empty() {
      headers.push(("Authorization".to_owned(), auth.clone()));
   }
   let response = sunbird::plugin::http::fetch(sunbird::plugin::http::Request {
      method,
      url: format!("{API}{path}"),
      headers,
      body: body.map(|text| text.as_bytes().to_vec()),
   })
   .await
   .map_err(|err| {
      match err {
         sunbird::plugin::http::FetchError::BadUrl => "bad-url".to_owned(),
         sunbird::plugin::http::FetchError::Timeout => "timeout".to_owned(),
         sunbird::plugin::http::FetchError::TooLarge => "too-large".to_owned(),
         sunbird::plugin::http::FetchError::Network(reason) => reason,
      }
   })?;
   let text = String::from_utf8_lossy(&response.body).into_owned();
   let value = sunbird::plugin::json::Value::parse(&text)
      .ok_or_else(|| format!("ReviewDB answered {}", response.status))?;
   let success = value.get("success").and_then(|field| field.boolean());
   let message = value.get("message").and_then(|field| field.text());
   if success == Some(false) && message.as_deref() == Some("Invalid Token") {
      logout("Your ReviewDB login expired, log in again");
      return Err("Your ReviewDB login expired, log in again".to_owned());
   }
   if success == Some(false) || !(200..300).contains(&response.status) {
      return Err(message.unwrap_or_else(|| format!("ReviewDB answered {}", response.status)));
   }
   T::from_json(value).ok_or_else(|| format!("ReviewDB answered {}", response.status))
}

fn logout(why: &str) {
   storage::delete("token");
   // The settings API can read a pasted token but only its owner can clear it.
   // Never fall back to that token after logging out or an expired login.
   if !token().is_empty() {
      let _ = storage::set("ignorePastedToken", "true");
   }
   if !why.is_empty() {
      toast(why);
   }
   forget_login();
}

async fn reload_all() {
   let users = PROFILES.with_borrow(|profiles| profiles.keys().copied().collect::<Vec<_>>());
   for user in users {
      refresh(user).await;
   }
}

fn can_vote(review: &Review) -> bool {
   review.id != 0 && review.type_ == 0
}

async fn me() -> Result<u64, String> {
   current_user().ok_or_else(|| "Discord has not finished signing in".to_owned())
}

async fn login() -> Result<(), String> {
   let location = authorize(CLIENT_ID, format!("{API}/auth"), vec![
      "identify".to_owned(),
   ])
   .await?;
   let response = sunbird::plugin::http::fetch(sunbird::plugin::http::Request {
      method:  sunbird::plugin::http::Method::Get,
      url:     format!("{location}&returnType=json&clientMod={CLIENT_MOD}"),
      headers: vec![("Accept".to_owned(), "application/json".to_owned())],
      body:    None,
   })
   .await
   .map_err(|err| {
      match err {
         sunbird::plugin::http::FetchError::BadUrl => "bad-url".to_owned(),
         sunbird::plugin::http::FetchError::Timeout => "timeout".to_owned(),
         sunbird::plugin::http::FetchError::TooLarge => "too-large".to_owned(),
         sunbird::plugin::http::FetchError::Network(reason) => reason,
      }
   })?;
   let text = String::from_utf8_lossy(&response.body).into_owned();
   let value = sunbird::plugin::json::Value::parse(&text)
      .ok_or_else(|| "ReviewDB login failed".to_owned())?;
   let success = value.get("success").and_then(|field| field.boolean());
   let token = value.get("token").and_then(|field| field.text());
   let message = value.get("message").and_then(|field| field.text());
   if success == Some(false) || token.is_none() {
      return Err(message.unwrap_or_else(|| "ReviewDB login failed".to_owned()));
   }
   set_storage_token(token.as_deref().unwrap_or_default());
   let _ = me().await?;
   toast("Logged in to ReviewDB");
   forget_login();
   reload_all().await;
   Ok(())
}

async fn login_and_tell() {
   if let Err(err) = login().await {
      toast(&err);
   }
}

async fn load(user: u64) -> Result<(), String> {
   for _ in 0..3 {
      let login = LOGINS.with_borrow(|logins| *logins);
      let (page, rating, votes) = fetch(user).await?;
      if LOGINS.with_borrow(|logins| *logins) != login {
         continue;
      }
      PROFILES.with_borrow_mut(|profiles| {
         let known = profiles.entry(user).or_default();
         known.page = Some(page);
         known.rating = rating;
         known.loaded = votes.is_some();
         known.votes = votes;
         known.load_error = None;
      });
      return Ok(());
   }
   Err("the ReviewDB login changed while loading".to_owned())
}

/// The ids of everyone blocked on Discord.
async fn blocked_users() -> HashSet<String> {
   let me = current_user();
   let known = BLOCKS.with_borrow(|known| {
      known
         .as_ref()
         .filter(|(of, at, _)| *of == me && now().saturating_sub(*at) < BLOCKS_KEPT_MS)
         .map(|(.., blocked)| blocked.clone())
   });
   if let Some(blocked) = known {
      return blocked;
   }
   let list = match discord_get("/users/@me/relationships".to_owned()).await {
      Ok(response) if response.status == 200 => sunbird::plugin::json::Value::parse(&response.body),
      Ok(response) => {
         write(
            Level::Warn,
            &format!("blocked users: HTTP {}", response.status),
         );
         None
      },
      Err(err) => {
         write(Level::Warn, &format!("blocked users: {err}"));
         None
      },
   };
   let Some(list) = list else {
      return HashSet::new();
   };
   let blocked = list
      .items()
      .iter()
      .filter(|one| one.get("type").and_then(|kind| kind.unsigned()) == Some(BLOCKED))
      .filter_map(|one| Some(one.get("id")?.unsigned()?.to_string()))
      .collect::<HashSet<_>>();
   BLOCKS.set(Some((me, now(), blocked.clone())));
   blocked
}

async fn fetch(
   user: u64,
) -> Result<(ReviewsPage, Option<f64>, Option<HashMap<u64, bool>>), String> {
   let offset =
      PROFILES.with_borrow(|profiles| profiles.get(&user).map(|known| known.offset).unwrap_or(0));
   let mut flags = 0;
   if settings_flag("disableAds") {
      flags |= 1;
   }
   if settings_flag("disableWarnings") {
      flags |= 2;
   }
   let mut page: ReviewsPage = call(
      &format!("/users/{user}/reviews?flags={flags}&offset={offset}"),
      sunbird::plugin::http::Method::Get,
      None,
   )
   .await?;
   if settings_flag("hideBlockedUsers") && current_user() != Some(user) {
      let blocked = blocked_users().await;
      page
         .reviews
         .retain(|review| !blocked.contains(&review.sender.discord_id));
   }
   let rating: RatingReply = call(
      &format!("/users/{user}/rating"),
      sunbird::plugin::http::Method::Get,
      None,
   )
   .await
   .unwrap_or_default();
   let votes = if token().is_empty() {
      Ok(VotesReply::default())
   } else {
      call::<VotesReply>(
         &format!("/users/{user}/reviews/votes"),
         sunbird::plugin::http::Method::Get,
         None,
      )
      .await
   };
   let vote_map = match votes {
      Ok(votes) => {
         Some(
            votes
               .votes
               .into_iter()
               .filter_map(|vote| {
                  let id = vote.review_id_a.or(vote.review_id_b)?;
                  Some((id, vote.is_upvote))
               })
               .collect::<HashMap<_, _>>(),
         )
      },
      Err(err) => {
         write(Level::Warn, &format!("ReviewDB votes: {err}"));
         None
      },
   };
   Ok((page, rating.rating, vote_map))
}

fn date(timestamp: u64) -> String {
   if timestamp == 0 {
      return String::new();
   }
   let ms = if timestamp > 100_000_000_000 {
      timestamp
   } else {
      timestamp * 1000
   };
   let days = (ms / 86_400_000) as i64;
   let z = days + 719468;
   let era = if z >= 0 { z } else { z - 146096 } / 146097;
   let doe = z - era * 146097;
   let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
   let mut year = yoe + era * 400;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let day = doy - (153 * mp + 2) / 5 + 1;
   let month = if mp < 10 { mp + 3 } else { mp - 9 };
   if month <= 2 {
      year += 1;
   }
   format!("{day:02}.{month:02}.{year:04}")
}

/// Image links in a review, shown as pictures, and the text without a lone
/// link.
fn media(comment: &str) -> (String, Vec<String>) {
   let images = comment
      .split(|c: char| c.is_whitespace())
      .filter(|token| token.starts_with("http://") || token.starts_with("https://"))
      .filter(|token| {
         let lowered = token.to_lowercase();
         [".gif", ".png", ".jpg", ".jpeg", ".webp"]
            .iter()
            .any(|ext| {
               lowered
                  .split('?')
                  .next()
                  .is_some_and(|part| part.ends_with(ext))
            })
            || lowered.contains("media.tenor.com/")
      })
      .map(|token| token.to_owned())
      .collect::<Vec<_>>();
   let text = if images.len() == 1 && comment.trim() == images[0] {
      String::new()
   } else {
      comment.to_owned()
   };
   (text, images)
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn text_node(value: &str, style: TextStyle, tag: u32) -> Result<Node, String> {
   Node::create(
      tag,
      &Component::Text(Text {
         value: value.to_owned(),
         style,
         color: None,
      }),
   )
   .map_err(|err| err.name().to_owned())
}

fn text_color(value: &str, style: TextStyle, color: u32, tag: u32) -> Result<Node, String> {
   Node::create(
      tag,
      &Component::Text(Text {
         value: value.to_owned(),
         style,
         color: Some(color),
      }),
   )
   .map_err(|err| err.name().to_owned())
}

/// The original's review field for who has yet to log in, which a click does.
fn login_node(user: u64) -> Result<Node, String> {
   let tag = register(Action::Login(user));
   let field = Node::create_box(tag, &BoxStyle {
      row:          true,
      gap:          0,
      align:        Align::Center,
      justify:      Justify::Start,
      wrap:         false,
      fill:         true,
      width:        None,
      min_width:    None,
      max_width:    None,
      height:       Some(44),
      padding:      (12, 0),
      margin:       (0, 0),
      background:   Some("input-background-default".to_owned()),
      border:       Some("input-border-default".to_owned()),
      border_width: 1,
      radius:       8,
      opacity:      1.0,
      hover:        None,
      pressable:    true,
   });
   let label = Node::create_label(next_tag(), &Label {
      text:    "You need to authorize to review users!".to_owned(),
      size:    16,
      weight:  400,
      color:   Some("text-muted".to_owned()),
      opacity: 1.0,
      clip:    true,
   });
   match (field, label) {
      (Ok(field), Ok(label)) => {
         field.insert(&label, None);
         Ok(field)
      },
      // Phones that can't draw the box.
      _ => {
         button_node(
            "Log in to ReviewDB with Discord",
            ButtonStyle::Primary,
            false,
            tag,
         )
      },
   }
}

fn button_node(label: &str, style: ButtonStyle, active: bool, tag: u32) -> Result<Node, String> {
   toggle_node(label, style, active, false, tag)
}

fn toggle_node(
   label: &str,
   style: ButtonStyle,
   active: bool,
   disabled: bool,
   tag: u32,
) -> Result<Node, String> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active,
         disabled,
      }),
   )
   .map_err(|err| err.name().to_owned())
}

fn image_node(url: &str, width: u32, height: u32, tag: u32) -> Result<Node, String> {
   Node::create(
      tag,
      &Component::Image(Image {
         url: url.to_owned(),
         width,
         height,
      }),
   )
   .map_err(|err| err.name().to_owned())
}

fn row(gap: Space, align: Align) -> Node {
   let tag = next_tag();
   Node::create(tag, &Component::Row(stack(gap, align)))
      .unwrap_or_else(|_| Node::create(0, &Component::Row(stack(gap, align))).unwrap())
}

fn column(gap: Space, align: Align) -> Node {
   let tag = next_tag();
   Node::create(tag, &Component::Column(stack(gap, align)))
      .unwrap_or_else(|_| Node::create(0, &Component::Column(stack(gap, align))).unwrap())
}

mod desktop;

fn on_desktop() -> bool {
   use sunbird::plugin::types::Platform;
   !matches!(
      sunbird::plugin::host::running_on(),
      Platform::Android | Platform::Ios
   )
}

/// Opens `user`'s reviews once their first page has loaded, so the dialog
/// opens with its count in the title.
async fn open_desktop(user: u64) {
   desktop::reset(user);
   refresh(user).await;
   if let Err(err) = desktop::open(user) {
      toast(&err);
   }
}

fn ensure_ui(user: u64, title: &str) -> Result<(), String> {
   let need =
      PROFILES.with_borrow(|profiles| profiles.get(&user).is_none_or(|known| known.ui.is_none()));
   if !need {
      return Ok(());
   }
   let root = column(Space::Md, Align::Stretch);
   let loading = text_node("Loading…", TextStyle::Muted, next_tag())?;
   root.insert(&loading, None);
   let shown = TAB.with_borrow(|tab| tab.as_ref().map(|tab| tab.show(user, &root)));
   let mounted = match shown {
      Some(shown) => shown,
      None => {
         let page = Node::create(PAGE_TAG, &Component::Column(stack(Space::Md, Align::Stretch)))
            .map_err(|err| err.name().to_owned())?;
         page.insert(&root, None);
         let mounted = open_page(title, &page);
         if let Some((before, _)) = PAGE.replace(Some((user, page)))
            && before != user
         {
            forget_ui(before);
         }
         mounted
      },
   }
   .map_err(|err| err.name().to_owned())?;
   PROFILES.with_borrow_mut(|profiles| {
      let known = profiles.entry(user).or_default();
      known.ui = Some(ProfileUi {
         root,
         mounted,
         children: vec![loading],
      });
   });
   Ok(())
}

fn build(user: u64) -> Result<(), String> {
   let first = NEXT_TAG.with_borrow(|tag| *tag);
   let built = if on_desktop() {
      desktop::draw(user)
   } else {
      build_nodes(user)
   };
   let fresh = first..NEXT_TAG.with_borrow(|tag| *tag);
   if built.is_err() {
      revoke(&fresh);
      return built;
   }
   let stale = PROFILES.with_borrow_mut(|profiles| {
      profiles
         .get_mut(&user)
         .map(|known| std::mem::replace(&mut known.tags, fresh))
   });
   if let Some(stale) = stale {
      revoke(&stale);
   }
   Ok(())
}

fn build_nodes(user: u64) -> Result<(), String> {
   PROFILES.with_borrow_mut(|profiles| -> Result<(), String> {
      let Some(known) = profiles.get_mut(&user) else {
         return Ok(());
      };
      let Some(ui) = known.ui.as_mut() else {
         return Ok(());
      };
      let mut new_children = Vec::new();
      let page = known.page.as_ref();
      let reviews = page.map(|page| page.reviews.as_slice()).unwrap_or(&[]);
      let count = page
         .and_then(|page| page.review_count)
         .unwrap_or(reviews.len() as u32);
      let rating = known.rating;
      let notice = known
         .notice
         .as_ref()
         .map(|notice| (notice.text.clone(), notice.error));
      let load_error = known.load_error.clone();
      let name = known.name.clone();
      let offset = known.offset;
      let has_next = page.and_then(|page| page.has_next_page).unwrap_or(false);
      let voted = known.votes.clone();
      let token_live = !token().is_empty();

      let mut push = |node: Node| new_children.push(node);

      push(text_node("USER REVIEWS", TextStyle::Heading, next_tag())?);
      let mut summary = format!("{count} review{}", if count == 1 { "" } else { "s" });
      if let Some(rating) = rating {
         summary = format!("{summary} · rating {rating}");
      }
      push(text_node(&summary, TextStyle::Muted, next_tag())?);

      if let Some(err) = load_error {
         push(text_color(
            &format!("Couldn't load reviews: {err}"),
            TextStyle::Muted,
            ERROR_COLOR,
            next_tag(),
         )?);
      }

      if let Some((text, error)) = notice {
         if error {
            push(text_color(
               &text,
               TextStyle::Muted,
               ERROR_COLOR,
               next_tag(),
            )?);
         } else {
            push(text_node(&text, TextStyle::Muted, next_tag())?);
         }
      }

      if token_live {
         let placeholder = name
            .as_ref()
            .map(|name| format!("Review @{name}"))
            .unwrap_or_else(|| "Write a review".to_owned());
         let input_tag = register(Action::Send(user));
         let draft = DRAFTS.with_borrow(|drafts| drafts.get(&user).cloned());
         let input = Node::create(
            input_tag,
            &Component::Input(Input {
               initial: draft.unwrap_or_default(),
               placeholder,
               style: InputStyle::Plain,
               multiline: false,
            }),
         )
         .map_err(|err| err.name().to_owned())?;
         push(input);
         let send = button_node("Send", ButtonStyle::Primary, false, input_tag)?;
         push(send);
      } else {
         push(login_node(user)?);
      }

      if page.is_some() && reviews.is_empty() {
         push(text_node("No reviews yet.", TextStyle::Muted, next_tag())?);
      }

      for review in reviews {
         let (text, images) = media(&review.comment);
         let entry = column(Space::Sm, Align::Stretch);
         let tag_avatar = next_tag();
         let mut avatar_bit = Vec::new();
         if let Some(url) = review
            .sender
            .profile_photo
            .as_ref()
            .filter(|url| !url.is_empty())
            && let Ok(avatar) = image_node(url, 32, 32, tag_avatar)
         {
            avatar_bit.push(avatar);
         }
         let title_col = column(Space::None, Align::Start);
         if let Ok(title) = text_node(&review.sender.username, TextStyle::Label, next_tag()) {
            title_col.insert(&title, None);
         }
         let subtitle = if settings_flag("hideTimestamps") {
            String::new()
         } else {
            date(review.timestamp)
         };
         if !subtitle.is_empty()
            && let Ok(sub) = text_node(&subtitle, TextStyle::Muted, next_tag())
         {
            title_col.insert(&sub, None);
         }
         let row_top = row(Space::Sm, Align::Center);
         for avatar in &avatar_bit {
            row_top.insert(avatar, None);
         }
         row_top.insert(&title_col, None);
         entry.insert(&row_top, None);

         if !text.is_empty()
            && let Ok(body) = text_node(&text, TextStyle::Body, next_tag())
         {
            entry.insert(&body, None);
         }
         for url in &images {
            if let Ok(picture) = image_node(url, 280, 160, next_tag()) {
               entry.insert(&picture, None);
            }
         }
         let badge_names = review
            .sender
            .badges
            .iter()
            .filter_map(|badge| badge.icon.as_ref().map(|_| badge.name.clone()))
            .collect::<Vec<_>>();
         if !badge_names.is_empty()
            && let Ok(badges) = text_node(&badge_names.join(" · "), TextStyle::Muted, next_tag())
         {
            entry.insert(&badges, None);
         }

         let unknown = voted.is_none();
         let vote = voted.as_ref().and_then(|votes| votes.get(&review.id).copied());
         if can_vote(review) {
            let set = row(Space::Sm, Align::Center);
            let up_tag = register(Action::Vote(user, review.clone(), true));
            let down_tag = register(Action::Vote(user, review.clone(), false));
            let up_active = vote == Some(true);
            if let Ok(up) = toggle_node("▲", ButtonStyle::Secondary, up_active, unknown, up_tag) {
               set.insert(&up, None);
            }
            if let Ok(score) = text_node(&format!("{}", review.score), TextStyle::Muted, next_tag())
            {
               set.insert(&score, None);
            }
            let down_active = vote == Some(false);
            if let Ok(down) =
               toggle_node("▼", ButtonStyle::Secondary, down_active, unknown, down_tag)
            {
               set.insert(&down, None);
            }
            entry.insert(&set, None);

            let actions = row(Space::Sm, Align::Center);
            let mine = current_user().is_some_and(|id| id.to_string() == review.sender.discord_id);
            if mine {
               let tag = register(Action::Delete(user, review.clone()));
               if let Ok(button) = button_node("Delete review", ButtonStyle::Danger, false, tag) {
                  actions.insert(&button, None);
               }
            } else {
               let report_tag = register(Action::Report(user, review.clone()));
               if let Ok(button) =
                  button_node("Report review", ButtonStyle::Danger, false, report_tag)
               {
                  actions.insert(&button, None);
               }
               let block_tag = register(Action::Block(user, review.clone()));
               if let Ok(button) = button_node(
                  &format!("Block {} on ReviewDB", review.sender.username),
                  ButtonStyle::Danger,
                  false,
                  block_tag,
               ) {
                  actions.insert(&button, None);
               }
            }
            entry.insert(&actions, None);
         }
         push(entry);
      }

      let mut pager_buttons = Vec::new();
      if offset > 0 {
         let tag = register(Action::Page(user, offset.saturating_sub(PAGE_SIZE)));
         if let Ok(button) = button_node("Previous", ButtonStyle::Secondary, false, tag) {
            pager_buttons.push(button);
         }
      }
      if has_next {
         let tag = register(Action::Page(user, offset + PAGE_SIZE));
         if let Ok(button) = button_node("Next", ButtonStyle::Secondary, false, tag) {
            pager_buttons.push(button);
         }
      }
      if !pager_buttons.is_empty() {
         let row_pager = row(Space::Sm, Align::Start);
         for button in &pager_buttons {
            row_pager.insert(button, None);
         }
         push(row_pager);
         let page_num = offset / PAGE_SIZE + 1;
         push(text_node(
            &format!("Page {page_num}"),
            TextStyle::Muted,
            next_tag(),
         )?);
      }
      if !reviews.is_empty() {
         push(text_node(
            "Tap a review's buttons to vote, report, block or delete it.",
            TextStyle::Muted,
            next_tag(),
         )?);
      }

      let children = std::mem::take(&mut ui.children);
      for child in &children {
         ui.root.remove(child);
      }
      for child in &new_children {
         ui.root.insert(child, None);
      }
      ui.children = new_children;
      Ok(())
   })
}

fn render(user: u64) {
   if let Err(err) = build(user) {
      toast(&err);
   }
}

async fn refresh(user: u64) {
   let not_loaded =
      PROFILES.with_borrow(|profiles| {
         profiles
            .get(&user)
            .is_none_or(|known| !known.loaded || known.load_error.is_some())
      });
   if not_loaded && let Err(err) = load(user).await {
      PROFILES.with_borrow_mut(|profiles| {
         profiles.entry(user).or_default().load_error = Some(err);
      });
   }
   if PROFILES.with_borrow(|profiles| {
      profiles
         .get(&user)
         .is_some_and(|known| known.name.is_none())
   }) {
      let _ = username(user).await;
   }
   render(user);
}

/// Learns the name of the server `guild`, whose reviews are titled with it.
async fn name_server(guild: u64) {
   PROFILES.with_borrow_mut(|profiles| profiles.entry(guild).or_default().server = true);
   if PROFILES.with_borrow(|profiles| {
      profiles
         .get(&guild)
         .is_some_and(|known| known.name.is_some())
   }) {
      return;
   }
   let Ok(response) = discord_get(format!("/guilds/{guild}")).await else {
      return;
   };
   let name = sunbird::plugin::json::Value::parse(&response.body)
      .and_then(|value| value.get("name")?.text())
      .unwrap_or_else(|| "Server".to_owned());
   PROFILES.with_borrow_mut(|profiles| profiles.entry(guild).or_default().name = Some(name));
}

/// The name on the profile of `user`, since Discord refuses `/users/{id}`.
async fn profile_name(user: u64) -> Option<String> {
   let path = format!("/users/{user}/profile?with_mutual_guilds=false");
   let response = discord_get(path).await.ok()?;
   let name = sunbird::plugin::json::Value::parse(&response.body)
      .and_then(|profile| profile.get("user")?.get("username")?.text());
   if name.is_none() {
      write(Level::Warn, &format!("name of a user: HTTP {}", response.status));
   }
   name
}

async fn username(user: u64) -> Option<String> {
   let known =
      PROFILES.with_borrow(|profiles| profiles.get(&user).and_then(|known| known.name.clone()));
   if let Some(name) = known {
      return Some(name);
   }
   let name = profile_name(user).await.filter(|name| !name.is_empty());
   PROFILES.with_borrow_mut(|profiles| {
      let known = profiles.entry(user).or_default();
      known.name = name.clone();
   });
   name
}

async fn act<F: std::future::Future<Output = Result<(), String>>>(
   user: u64,
   reload: bool,
   work: F,
) {
   let result = work.await;
   PROFILES.with_borrow_mut(|profiles| {
      let known = profiles.entry(user).or_default();
      match result {
         Ok(()) => {
            known.notice = None;
            if reload {
               known.page = None;
               known.loaded = false;
            }
         },
         Err(err) => {
            known.notice = Some(Notice {
               text:  err,
               error: true,
            });
         },
      }
   });
   refresh(user).await;
}

async fn submit_async(user: u64, comment: &str) {
   let text = comment.trim();
   if token().is_empty() {
      login_and_tell().await;
      return;
   }
   if text.is_empty() || text.len() > MAX_LENGTH {
      toast(&format!("Reviews are 1 to {MAX_LENGTH} characters"));
      return;
   }
   let body = CommentBody {
      token:   token(),
      comment: text.to_owned(),
   }
   .to_json();
   let sent = text.to_owned();
   act(user, true, async move {
      let reply = call::<Reply>(
         &format!("/users/{user}/reviews"),
         sunbird::plugin::http::Method::Put,
         Some(&body),
      )
      .await?;
      toast(&reply.message.unwrap_or_else(|| "Review saved".to_owned()));
      DRAFTS.with_borrow_mut(|drafts| {
         if drafts.get(&user).is_some_and(|draft| draft.trim() == sent) {
            drafts.remove(&user);
         }
      });
      PROFILES.with_borrow_mut(|profiles| {
         let known = profiles.entry(user).or_default();
         known.offset = 0;
      });
      Ok(())
   })
   .await;
}

async fn page(user: u64, offset: u32) {
   let previous = PROFILES.with_borrow_mut(|profiles| {
      let known = profiles.entry(user).or_default();
      std::mem::replace(&mut known.offset, offset)
   });
   if let Err(err) = load(user).await {
      PROFILES.with_borrow_mut(|profiles| {
         let known = profiles.entry(user).or_default();
         known.offset = previous;
         known.load_error = Some(err);
      });
   }
   render(user);
}

async fn vote(user: u64, review: &Review, up: bool) {
   if token().is_empty() {
      login_and_tell().await;
      return;
   }
   let Some(current) = PROFILES.with_borrow(|profiles| {
      let votes = profiles.get(&user)?.votes.as_ref()?;
      Some(votes.get(&review.id).copied())
   }) else {
      toast("Your ReviewDB votes haven't loaded yet");
      return;
   };
   let id = review.id;
   act(user, true, async move {
      if current == Some(up) {
         call::<Reply>(
            &format!("/reviews/{id}/vote"),
            sunbird::plugin::http::Method::Delete,
            Some(&EmptyBody { token: token() }.to_json()),
         )
         .await?;
      } else {
         call::<Reply>(
            &format!("/reviews/{id}/vote"),
            sunbird::plugin::http::Method::Post,
            Some(
               &VoteBody {
                  token:     token(),
                  is_upvote: up,
               }
               .to_json(),
            ),
         )
         .await?;
      }
      Ok(())
   })
   .await;
}

async fn confirm(title: &str, message: &str, yes: &str) -> bool {
   let options = vec![
      UiChoice {
         label:  yes.to_owned(),
         icon:   None,
         danger: false,
      },
      UiChoice {
         label:  "Cancel".to_owned(),
         icon:   None,
         danger: false,
      },
   ];
   let picked = choose(Some(title.to_owned()), Some(message.to_owned()), options).await;
   picked == Some(0)
}

async fn report(user: u64, review: &Review) {
   if token().is_empty() {
      login_and_tell().await;
      return;
   }
   if !confirm(
      "Report review?",
      "Report this review to ReviewDB's moderators?",
      "Report",
   )
   .await
   {
      return;
   }
   let id = review.id;
   act(user, false, async move {
      let reply = call::<Reply>(
         "/reports",
         sunbird::plugin::http::Method::Post,
         Some(
            &ReviewIdBody {
               token:    token(),
               reviewid: id,
            }
            .to_json(),
         ),
      )
      .await?;
      toast(
         &reply
            .message
            .unwrap_or_else(|| "Review reported".to_owned()),
      );
      Ok(())
   })
   .await;
}

async fn block(user: u64, review: &Review) {
   if token().is_empty() {
      login_and_tell().await;
      return;
   }
   let username = review.sender.username.clone();
   let discord_id = review.sender.discord_id.clone();
   if !confirm(
      &format!("Block {username}?"),
      "You won't see their reviews anymore.",
      "Block",
   )
   .await
   {
      return;
   }
   act(user, true, async move {
      let reply = call::<Reply>(
         "/blocks",
         sunbird::plugin::http::Method::Patch,
         Some(
            &ActionBody {
               token:      token(),
               action:     "block".to_owned(),
               discord_id,
            }
            .to_json(),
         ),
      )
      .await?;
      toast(&reply.message.unwrap_or_else(|| "Blocked".to_owned()));
      PROFILES.with_borrow_mut(|profiles| {
         for known in profiles.values_mut() {
            known.loaded = false;
         }
      });
      Ok(())
   })
   .await;
}

async fn delete_review(user: u64, review: &Review) {
   if token().is_empty() {
      login_and_tell().await;
      return;
   }
   if !confirm("Delete review?", "This cannot be undone.", "Delete").await {
      return;
   }
   let id = review.id;
   act(user, true, async move {
      let reply = call::<Reply>(
         "/users/0/reviews",
         sunbird::plugin::http::Method::Delete,
         Some(
            &ReviewIdBody {
               token:    token(),
               reviewid: id,
            }
            .to_json(),
         ),
      )
      .await?;
      toast(&reply.message.unwrap_or_else(|| "Review deleted".to_owned()));
      Ok(())
   })
   .await;
}

async fn show_blocks() {
   if token().is_empty() {
      toast("Log in to ReviewDB first");
      return;
   }
   match call::<BlocksReply>("/blocks", sunbird::plugin::http::Method::Get, None).await {
      Ok(reply) => {
         let users = reply.users;
         if users.is_empty() {
            toast("You haven't blocked anyone on ReviewDB");
            return;
         }
         let options = users
            .iter()
            .map(|user| {
               UiChoice {
                  label:  user.username.clone(),
                  icon:   None,
                  danger: false,
               }
            })
            .collect::<Vec<_>>();
         let picked = choose(Some("Tap someone to unblock".to_owned()), None, options).await;
         let Some(index) = picked else {
            return;
         };
         let Some(user) = users.get(index as usize) else {
            return;
         };
         let username = user.username.clone();
         let discord_id = user.discord_id.clone();
         if !confirm(
            &format!("Unblock {username}?"),
            "Their reviews show again.",
            "Unblock",
         )
         .await
         {
            return;
         }
         match call::<Reply>(
            "/blocks",
            sunbird::plugin::http::Method::Patch,
            Some(
               &ActionBody {
                  token:      token(),
                  action:     "unblock".to_owned(),
                  discord_id,
               }
               .to_json(),
            ),
         )
         .await
         {
            Ok(reply) => {
               toast(&reply.message.unwrap_or_else(|| "Unblocked".to_owned()));
               PROFILES.with_borrow_mut(|profiles| {
                  for known in profiles.values_mut() {
                     known.page = None;
                     known.loaded = false;
                  }
               });
               reload_all().await;
            },
            Err(err) => toast(&err),
         }
      },
      Err(err) => {
         write(Level::Warn, &format!("show blocks: {err}"));
         toast(&err);
      },
   }
}

async fn check_inbox() {
   if token().is_empty() || !settings_flag("notify") {
      return;
   }
   let reply = match call::<MeReply>(
      "/users",
      sunbird::plugin::http::Method::Post,
      Some(&EmptyBody { token: token() }.to_json()),
   )
   .await
   {
      Ok(reply) => reply,
      Err(err) => {
         write(Level::Warn, &format!("ReviewDB notices: {err}"));
         return;
      },
   };
   let last = storage::get("lastReviewId")
      .and_then(|json| u64::parse(&json))
      .unwrap_or(0);
   if let Some(last_review_id) = reply.last_review_id
      && last_review_id > last
   {
      let _ = storage::set("lastReviewId", &last_review_id.to_json());
      if last != 0 {
         toast("You have new reviews on your profile");
      }
   }
   if let Some(notice) = reply.notification {
      choose(
         Some(notice.title.clone()),
         Some(notice.content.clone()),
         vec![UiChoice {
            label:  "OK".to_owned(),
            icon:   None,
            danger: false,
         }],
      )
      .await;
      let _ = call::<Reply>(
         &format!("/notifications?id={}", notice.id),
         sunbird::plugin::http::Method::Patch,
         Some(&EmptyBody { token: token() }.to_json()),
      )
      .await;
   }
}

/// Drops the reviews UI held for `user`, once its page closed.
fn forget_ui(user: u64) {
   PROFILES.with_borrow_mut(|profiles| {
      if let Some(known) = profiles.get_mut(&user) {
         known.ui = None;
      }
   });
}

/// Opens the reviews of `id` (a user or a server) on a page of its own, as
/// the original's reviews modal.
async fn open_reviews(id: u64, title: &str) {
   if on_desktop() {
      open_desktop(id).await;
      refresh_profile(id);
      return;
   }
   forget_ui(id);
   PROFILES.with_borrow_mut(|profiles| {
      if let Some(known) = profiles.get_mut(&id) {
         known.loaded = false;
      }
   });
   if let Err(err) = ensure_ui(id, title) {
      write(Level::Warn, &format!("reviews page: {err}"));
      toast("Couldn't open the reviews");
      return;
   }
   refresh(id).await;
   refresh_profile(id);
}

/// One button of the `profile` surface.
#[derive(sunbird_sdk::ToJson)]
struct ProfileButton {
   id:    String,
   label: String,
}

/// The `buttons` answer for the profile in `payload`: a User Reviews button
/// with the count, standing in for the original's reviews card.
fn profile_buttons(payload: &str) -> Option<String> {
   let user = sunbird::plugin::json::Value::parse(payload)?
      .get("user")?
      .text()?
      .parse::<u64>()
      .ok()?;
   let known = PROFILES.with_borrow(|profiles| {
      profiles
         .get(&user)
         .and_then(|known| known.page.as_ref())
         .map(|page| page.review_count.unwrap_or(page.reviews.len() as u32))
   });
   let label = match known {
      Some(0) => "User Reviews · No reviews yet".to_owned(),
      Some(count) => format!("User Reviews ({count})"),
      None => {
         defer(COUNT_TAG, user);
         "User Reviews".to_owned()
      },
   };
   Some(
      vec![ProfileButton {
         id: BUTTON.to_owned(),
         label,
      }]
      .to_json(),
   )
}

/// Redraws `user`'s profile buttons where the profile surface is in use.
fn refresh_profile(user: u64) {
   if HOOKS.with_borrow(|(listeners, _)| !listeners.is_empty()) {
      let _ = surface_call(
         Surface::Profile.name(),
         ProfileOp::Refresh.name(),
         &format!("{{\"user\":\"{user}\"}}"),
      );
   }
}

/// Listens for the profile's buttons, the rows of its More menu and presses on
/// both. Empty where the host has no profile surface.
fn listen_profile() -> Vec<Listener> {
   let buttons = listen(PROFILE_TAG, Surface::Profile.name(), ProfileKind::Buttons.name(), "null");
   let pressed = listen(PROFILE_TAG, Surface::Profile.name(), ProfileKind::Pressed.name(), "null");
   match (buttons, pressed) {
      (Ok(buttons), Ok(pressed)) => {
         let mut listeners = vec![buttons, pressed];
         match listen(
            PROFILE_TAG,
            Surface::Profile.name(),
            ProfileKind::OverflowRows.name(),
            "null",
         ) {
            Ok(rows) => listeners.push(rows),
            Err(err) => {
               write(
                  Level::Info,
                  &format!("no row in the profile's More menu: {}", err.name()),
               );
            },
         }
         listeners
      },
      _ => Vec::new(),
   }
}

/// The original's "View Reviews" rows on people and servers.
fn menu_rows() -> Vec<sunbird::plugin::ui::Action> {
   [(USER_MENU_TAG, MenuTarget::User), (GUILD_MENU_TAG, MenuTarget::Guild)]
      .into_iter()
      .filter_map(|(tag, target)| {
         add_menu_action(tag, target, &MenuAction {
            row:         UiChoice {
               label:  "View Reviews".to_owned(),
               icon:   Some(Icon::Mana("WindowLaunch".to_owned())),
               danger: false,
            },
            priority:    0,
            conditional: false,
            children:    Vec::new(),
         })
         .map_err(|err| write(Level::Info, &format!("no View Reviews row: {}", err.name())))
         .ok()
      })
      .collect()
}

fn update_settings() {
   let logged_in = !token().is_empty();
   let (key, action, status) = if logged_in {
      ("logout", "Log out", "Logged in")
   } else {
      ("login", "Log in", "Not logged in")
   };
   define_settings(&[
      Spec {
         key:         key.to_owned(),
         title:       action.to_owned(),
         description: Some(format!("ReviewDB account\n{status}")),
         kind:        Kind::Button(None),
      },
      Spec {
         key:         "token".to_owned(),
         title:       "Manual token (advanced)".to_owned(),
         description: Some("Only enter a token if you can't log in with Discord.".to_owned()),
         kind:        Kind::Secret(String::new()),
      },
      Spec {
         key:         "blocks".to_owned(),
         title:       "Manage blocks".to_owned(),
         description: Some(
            "Blocked users\nView or unblock people you've blocked on ReviewDB.".to_owned(),
         ),
         kind:        Kind::Button(None),
      },
      Spec {
         key:         "disableAds".to_owned(),
         title:       "Hide ReviewDB ads".to_owned(),
         description: None,
         kind:        Kind::Switch(SwitchSpec {
            default: false,
            holds:   None,
         }),
      },
      Spec {
         key:         "disableWarnings".to_owned(),
         title:       "Hide ReviewDB warnings".to_owned(),
         description: None,
         kind:        Kind::Switch(SwitchSpec {
            default: false,
            holds:   None,
         }),
      },
      Spec {
         key:         "hideTimestamps".to_owned(),
         title:       "Hide timestamps".to_owned(),
         description: Some("Hide timestamps on reviews".to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: false,
            holds:   None,
         }),
      },
      Spec {
         key:         "hideBlockedUsers".to_owned(),
         title:       "Hide blocked users".to_owned(),
         description: Some(
            "Hide reviews from blocked users. Your own profile always shows every review.".to_owned(),
         ),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      },
      Spec {
         key:         "mine".to_owned(),
         title:       "View my reviews".to_owned(),
         description: Some("Reviews people left on your profile".to_owned()),
         kind:        Kind::Button(None),
      },
      Spec {
         key:         "notify".to_owned(),
         title:       "New review notices".to_owned(),
         description: Some("Check for new reviews when Discord starts.".to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      },
   ]);
}

struct ReviewDb;

#[sunbird_sdk::plugin(
   grants: [discord_write, http, surfaces],
   description: "Read and write reviews of people and servers with ReviewDB, from their profile or the menu on them",
   version: "0.3.4-cc.4",
   author: "mantikafasi",
// The first loader with the box and label nodes of the login field. A
// component that imports what the loader lacks doesn't load at all.
   min_sunbird: "2026.12.20.2205",
)]
impl Plugin for ReviewDb {
   async fn init() -> Result<(), String> {
      update_settings();
      // A saved manual token becomes readable only after its first definition.
      if !token().is_empty() {
         update_settings();
      }
      // A User Reviews button on profiles where the host has the profile
      // surface, else the older Reviews tab; View Reviews rows either way.
      let listeners = listen_profile();
      if listeners.is_empty() {
         match add_profile_tab(TAB_TAG, "Reviews", 0) {
            Ok(tab) => TAB.set(Some(tab)),
            Err(err) => write(Level::Warn, &format!("tab: {}", err.name())),
         }
      }
      HOOKS.set((listeners, menu_rows()));
      // The tab works before Discord signs in.
      if me().await.is_ok() {
         check_inbox().await;
      }
      Ok(())
   }

   async fn setting_changed(key: String, value: SettingValue) {
      if matches!(
         key.as_str(),
         "disableAds" | "disableWarnings" | "hideBlockedUsers"
      ) {
         let shown = PROFILES.with_borrow_mut(|profiles| {
            profiles
               .iter_mut()
               .filter_map(|(user, known)| {
                  known.loaded = false;
                  known.ui.is_some().then_some(*user)
               })
               .collect::<Vec<_>>()
         });
         for user in shown {
            refresh(user).await;
         }
         return;
      }
      if key == "token"
         && let SettingValue::Text(text) = value
      {
         if !text.trim().is_empty() {
            storage::delete("token");
         }
         storage::delete("ignorePastedToken");
         forget_login();
         reload_all().await;
      }
   }

   async fn setting_pressed(key: String) {
      match key.as_str() {
         "login" => login_and_tell().await,
         "logout" => {
            logout("Logged out of ReviewDB");
            reload_all().await;
         },
         "blocks" => show_blocks().await,
         "mine" => match me().await {
            Ok(id) => open_reviews(id, "My Reviews").await,
            Err(err) => toast(&err),
         },
         _ => {},
      }
   }

   async fn menu_action(tag: u32, _child: Option<u32>, _target: MenuTarget, id: u64) {
      if tag == USER_MENU_TAG {
         open_reviews(id, "User Reviews").await;
      } else if tag == GUILD_MENU_TAG {
         name_server(id).await;
         open_reviews(id, "Server Reviews").await;
      }
   }

   async fn deferred(tag: u32, id: u64) {
      if tag != COUNT_TAG {
         return;
      }
      let loaded = PROFILES.with_borrow(|profiles| profiles.get(&id).is_some_and(|known| known.page.is_some()));
      if !loaded && load(id).await.is_ok() {
         refresh_profile(id);
      }
   }

   fn surface_filter(tag: u32, _area: String, kind: String, payload: String) -> Option<String> {
      if tag != PROFILE_TAG {
         return None;
      }
      if kind == ProfileKind::OverflowRows.name() {
         return Some(format!(
            r#"[{{"id":"{OVERFLOW_ROW}","label":"View Reviews"}}]"#
         ));
      }
      (kind == ProfileKind::Buttons.name()).then(|| profile_buttons(&payload))?
   }

   async fn surface_event(tag: u32, _area: String, kind: String, payload: String) {
      if tag != PROFILE_TAG || kind != ProfileKind::Pressed.name() {
         return;
      }
      let Some(payload) = sunbird::plugin::json::Value::parse(&payload) else { return };
      let what = payload.get("what").and_then(|what| what.text());
      let id = payload.get("id").and_then(|id| id.text());
      if !matches!(
         (what.as_deref(), id.as_deref()),
         (Some("button"), Some(BUTTON)) | (Some("overflow"), Some(OVERFLOW_ROW))
      ) {
         return;
      }
      if let Some(user) = payload.get("user").and_then(|user| user.text()).and_then(|user| user.parse().ok()) {
         open_reviews(user, "User Reviews").await;
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      if tag == PAGE_TAG && matches!(event, Event::Dismissed) {
         if let Some((user, _)) = PAGE.take() {
            forget_ui(user);
         }
         return;
      }
      match event {
         Event::Opened(user) if on_desktop() => open_desktop(user).await,
         Event::Opened(user) => {
            if let Err(err) = ensure_ui(user, "User Reviews") {
               write(Level::Warn, &format!("show tab: {err}"));
            }
            let _ = refresh(user).await;
         },
         Event::Dismissed if on_desktop() => desktop::dismiss(tag),
         Event::Press => {
            let action = TAGS.with_borrow(|tags| tags.get(&tag).cloned());
            match action {
               Some(Action::Vote(user, review, up)) => vote(user, &review, up).await,
               Some(Action::Delete(user, review)) => delete_review(user, &review).await,
               Some(Action::Report(user, review)) => report(user, &review).await,
               Some(Action::Block(user, review)) => block(user, &review).await,
               Some(Action::Page(user, offset)) => page(user, offset).await,
               Some(Action::Send(user)) => {
                  let text = DRAFTS.with_borrow(|drafts| drafts.get(&user).cloned());
                  submit_async(user, &text.unwrap_or_default()).await;
               },
               Some(Action::Login(_user)) => {
                  toast("Opening authorization window...");
                  login_and_tell().await;
               },
               _ => {},
            }
         },
         Event::Input(text) => {
            let draft_of = TAGS.with_borrow(|tags| {
               match tags.get(&tag) {
                  Some(Action::Send(user)) => Some(*user),
                  _ => None,
               }
            });
            if let Some(user) = draft_of {
               DRAFTS.with_borrow_mut(|drafts| drafts.insert(user, text));
            }
         },
         _ => {},
      }
   }
}
