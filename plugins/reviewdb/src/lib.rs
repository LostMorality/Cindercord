//! Port of Equicord's ReviewDB by mantikafasi and V.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/reviewDB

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
      local_offset,
      now,
      sleep,
   },
   log::{
      Level,
      write,
   },
   settings::{
      Field,
      FieldKind,
      Kind,
      SwitchSpec,
      Value as SettingValue,
      define_page,
      get as get_setting,
      set as set_setting,
   },
   storage,
   stores::{
      Cell,
      sql,
   },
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
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   NoticesOp,
   ProfileKind,
   ProfileOp,
   Surface,
   ToastKind,
   toast_args,
};

const API: &str = "https://manti.vendicated.dev/api/reviewdb";
const CLIENT_ID: u64 = 915703782174752809;
const CLIENT_MOD: &str = "fairecord";
const SITE: &str = "https://reviewdb.mantikafasi.dev";
const SPONSOR: &str = "https://github.com/sponsors/mantikafasi";
const SUPPORT_SERVER: &str = "https://discord.gg/eWPBSbvznt";
const PAGE_SIZE: u32 = 50;
const ERROR_COLOR: u32 = 0xF23F42;
const POSITIVE_COLOR: u32 = 0x23A55A;
/// `ReviewType` of what ReviewDB says itself.
const SYSTEM: u32 = 3;
/// `NotificationType` of a ban.
const BAN: i64 = 1;
/// `UserType` of ReviewDB's admins.
const ADMIN: i64 = 1;
/// How long after its start the plugin looks for new reviews.
const INBOX_WAIT_MS: u32 = 4000;
const NETWORK_ERROR: &str = "Network error: Failed to connect to ReviewDB.";
const UNEXPECTED: &str = "ReviewDB: unexpected answer";
const SYSTEM_SENDER: &str = "1134864775000629298";
const SYSTEM_PHOTO: &str = "https://cdn.discordapp.com/avatars/1134864775000629298/3f87ad315b32ee464d84f1270c8d1b37.png?size=256&format=webp&quality=lossless";
/// What the host says when the user closes the authorize screen, which needs
/// no answer.
const DECLINED: &str = "authorize: the user declined";
const TAB_TAG: u32 = 0x1000;
const PROFILE_TAG: u32 = 0x1001;
const USER_MENU_TAG: u32 = 0x1002;
const GUILD_MENU_TAG: u32 = 0x1003;
const COUNT_TAG: u32 = 0x1004;
const PAGE_TAG: u32 = 0x1005;
const INBOX_TAG: u32 = 0x1006;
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
   #[json(rename = "redirectURL")]
   #[json(default)]
   link: Option<String>,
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
   #[json(rename = "hasOptedOut")]
   #[json(default)]
   opted_out:     Option<bool>,
}

#[derive(sunbird_sdk::FromJson, Default, Debug)]
struct MeReply {
   #[json(rename = "lastReviewID")]
   last_review_id: Option<u64>,
   #[json(default)]
   notification:   Option<ReviewNotice>,
   #[json(rename = "type")]
   #[json(default)]
   type_:          Option<i64>,
   #[json(rename = "blockedUsers")]
   #[json(default)]
   blocked:        Option<Vec<String>>,
}

#[derive(sunbird_sdk::FromJson, Debug)]
struct ReviewNotice {
   id:      u64,
   title:   String,
   content: String,
   #[json(rename = "type")]
   #[json(default)]
   type_:   Option<i64>,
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

#[derive(sunbird_sdk::ToJson)]
struct CommentBody {
   userid:  String,
   comment: String,
}

#[derive(sunbird_sdk::ToJson)]
struct VoteBody {
   #[json(rename = "isUpvote")]
   is_upvote: bool,
}

#[derive(sunbird_sdk::ToJson)]
struct ReviewIdBody {
   reviewid: u64,
}

#[derive(sunbird_sdk::ToJson)]
struct ActionBody {
   action:     String,
   #[json(rename = "discordId")]
   discord_id: String,
}

/// What ReviewDB said of the account.
#[derive(Default)]
struct Account {
   admin:   bool,
   blocked: HashSet<String>,
}

/// An [`Account`] as it is kept until ReviewDB is asked again.
#[derive(sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct KeptAccount {
   admin:   bool,
   blocked: Vec<String>,
}

#[derive(Default)]
struct Known {
   page:       Option<ReviewsPage>,
   rating:     Option<f64>,
   votes:      Option<HashMap<u64, bool>>,
   offset:     u32,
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
   /// Opens someone's profile.
   Profile(u64),
   /// Shows all of a long review.
   Expand(u64),
   /// Opens the page of a badge.
   Link(String),
   Blocks,
   Unblock(String),
}

/// Whose block list it is, when it was read, and who is on it.
type Blocks = (Option<u64>, u64, HashSet<String>);

thread_local! {
   static BLOCKS: RefCell<Option<Blocks>> = const { RefCell::new(None) };
   static ACCOUNT: RefCell<Account> = RefCell::default();
   /// The reviews whose vote is on its way.
   static VOTING: RefCell<HashSet<u64>> = RefCell::default();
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

/// The account in front and its login, to tell after a wait whether what was
/// asked for is still about them.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Session {
   user:  Option<u64>,
   login: u64,
}

impl Session {
   fn now() -> Self {
      Self {
         user:  current_user(),
         login: LOGINS.with_borrow(|logins| *logins),
      }
   }

   fn ended(self) -> bool {
      self != Self::now()
   }
}

/// A toast that looks like `kind`, or a plain one where the client has no
/// others.
fn say(kind: ToastKind, text: &str) {
   let args = toast_args(text, kind);
   if surface_call(Surface::Notices.name(), NoticesOp::Toast.name(), &args).is_err() {
      toast(text);
   }
}

/// Where the login of the account in front is kept.
fn token_key() -> Option<String> {
   current_user().map(|user| format!("token-{user}"))
}

fn stored(key: &str) -> Option<String> {
   storage::get(key)
      .and_then(|json| String::parse(&json))
      .filter(|token| !token.is_empty())
}

fn token() -> String {
   let key = token_key();
   if let Some(own) = key.as_deref().and_then(stored) {
      return own;
   }
   if storage::get("ignorePastedToken").is_some() {
      return String::new();
   }
   match get_setting("token") {
      SettingValue::Text(text) => text.trim().to_owned(),
      _ => String::new(),
   }
}

fn set_storage_token(user: u64, token: &str) -> bool {
   match storage::set(&format!("token-{user}"), &token.to_json()) {
      Ok(()) => true,
      Err(err) => {
         write(Level::Warn, &format!("keeping the login: {}", err.name()));
         false
      },
   }
}

/// Gives the login from before each account had one of its own to the account
/// it belongs to, which may not be the one in front. ReviewDB says whose it is;
/// until it does, the login is kept but not used.
async fn claim_token() {
   let Some(old) = stored("token") else {
      return;
   };
   let answer = request("/users", sunbird::plugin::http::Method::Post, None, &old).await;
   // A new login or a manual token may have replaced it meanwhile.
   if stored("token").as_ref() != Some(&old) {
      return;
   }
   let Ok((status, Some(value))) = answer else {
      return;
   };
   if value
      .get("message")
      .and_then(|field| field.text())
      .as_deref()
      == Some("Invalid Token")
   {
      storage::delete("token");
      return;
   }
   if !(200..300).contains(&status) {
      return;
   }
   let Some(owner) = value.get("discordID").and_then(|id| id.unsigned()) else {
      write(Level::Warn, "ReviewDB didn't say whose the old login is");
      return;
   };
   if stored(&format!("token-{owner}")).is_none() && !set_storage_token(owner, &old) {
      return;
   }
   storage::delete("token");
   if current_user() == Some(owner) {
      forget_login();
   }
}

fn delete_token() {
   storage::delete("token");
   if let Some(key) = token_key() {
      storage::delete(&key);
   }
}

/// Where what ReviewDB said of the account in front is kept.
fn account_key() -> Option<String> {
   current_user().map(|user| format!("account-{user}"))
}

/// Takes up what ReviewDB said of the account in front when last asked.
fn load_account() {
   let kept = account_key()
      .and_then(|key| storage::get(&key))
      .and_then(|json| KeptAccount::parse(&json));
   ACCOUNT.set(kept.map_or_else(Account::default, |kept| {
      Account {
         admin:   kept.admin,
         blocked: kept.blocked.into_iter().collect(),
      }
   }));
}

fn keep_account() {
   let Some(key) = account_key() else {
      return;
   };
   let kept = ACCOUNT.with_borrow(|account| {
      KeptAccount {
         admin:   account.admin,
         blocked: account.blocked.iter().cloned().collect(),
      }
   });
   if let Err(err) = storage::set(&key, &kept.to_json()) {
      write(Level::Warn, &format!("keeping the account: {}", err.name()));
   }
}

fn settings_flag(key: &str) -> bool {
   match get_setting(key) {
      SettingValue::Switch(on) => on,
      _ => false,
   }
}

/// The status ReviewDB answers with, and what it says, if anything.
async fn request(
   path: &str,
   method: sunbird::plugin::http::Method,
   body: Option<&str>,
   auth: &str,
) -> Result<(u16, Option<sunbird::plugin::json::Value>), String> {
   let mut headers = vec![("Accept".to_owned(), "application/json".to_owned())];
   if !auth.is_empty() {
      headers.push(("Authorization".to_owned(), auth.to_owned()));
   }
   if body.is_some() {
      headers.push(("Content-Type".to_owned(), "application/json".to_owned()));
   }
   let response = sunbird::plugin::http::fetch(sunbird::plugin::http::Request {
      method,
      url: format!("{API}{path}"),
      headers,
      body: body.map(|text| text.as_bytes().to_vec()),
   })
   .await
   .map_err(|err| {
      write(Level::Warn, &format!("ReviewDB {path}: {err:?}"));
      NETWORK_ERROR.to_owned()
   })?;
   let text = String::from_utf8_lossy(&response.body).into_owned();
   let value = sunbird::plugin::json::Value::parse(&text);
   if value.is_none() && !text.trim().is_empty() && (200..300).contains(&response.status) {
      write(
         Level::Warn,
         &format!("ReviewDB {path}: the answer isn't JSON"),
      );
      return Err(UNEXPECTED.to_owned());
   }
   Ok((response.status, value))
}

/// What ReviewDB answers the account, else what went wrong. A login it no
/// longer takes is forgotten.
async fn answer(
   path: &str,
   method: sunbird::plugin::http::Method,
   body: Option<&str>,
) -> Result<sunbird::plugin::json::Value, String> {
   let asked_with = token();
   let (status, value) = request(path, method, body, &asked_with).await?;
   let field = |key: &str| value.as_ref()?.get(key);
   let success = field("success").and_then(|field| field.boolean());
   let message = field("message").and_then(|field| field.text());
   if success == Some(false) && message.as_deref() == Some("Invalid Token") {
      // Another account may be in front by now, whose login is still good.
      if token() == asked_with {
         logout("");
      }
      return Err("Your ReviewDB login expired, log in again".to_owned());
   }
   let failed = || format!("ReviewDB: Request failed with status {status}");
   if success == Some(false) || !(200..300).contains(&status) {
      return Err(message.unwrap_or_else(failed));
   }
   value
      .or_else(|| sunbird::plugin::json::Value::parse("{}"))
      .ok_or_else(failed)
}

async fn call<T: FromJson + std::fmt::Debug>(
   path: &str,
   method: sunbird::plugin::http::Method,
   body: Option<&str>,
) -> Result<T, String> {
   T::from_json(answer(path, method, body).await?)
      .ok_or_else(|| UNEXPECTED.to_owned())
}

fn logout(why: &str) {
   delete_token();
   ACCOUNT.take();
   if let Some(key) = account_key() {
      storage::delete(&key);
   }
   // The settings API can read a pasted token but only its owner can clear it.
   // Never fall back to that token after logging out or an expired login.
   if !token().is_empty() {
      let _ = storage::set("ignorePastedToken", "true");
   }
   if !why.is_empty() {
      say(ToastKind::Message, why);
   }
   forget_login();
}

/// Loads the reviews on screen again. The others load when they next show.
async fn reload_shown() {
   let users = if on_desktop() {
      desktop::showing().into_iter().collect::<Vec<_>>()
   } else {
      PROFILES.with_borrow(|profiles| {
         profiles
            .iter()
            .filter(|(_, known)| known.ui.is_some())
            .map(|(user, _)| *user)
            .collect()
      })
   };
   for user in users {
      refresh(user).await;
   }
}

fn is_system(review: &Review) -> bool {
   review.type_ == SYSTEM
}

/// Whether `review` has votes and buttons, which ReviewDB's own notes lack.
fn can_vote(review: &Review) -> bool {
   review.id != 0
}

fn is_mine(review: &Review) -> bool {
   current_user().is_some_and(|me| me.to_string() == review.sender.discord_id)
}

/// Whether the account can report `review` on the profile of `user`, block its
/// author and delete it.
fn allowed(user: u64, review: &Review) -> (bool, bool, bool) {
   let mine = is_mine(review);
   let my_profile = current_user() == Some(user);
   let admin = ACCOUNT.with_borrow(|account| account.admin);
   (!mine, my_profile && !mine, my_profile || mine || admin)
}

fn is_blocked(sender: &Sender) -> bool {
   ACCOUNT.with_borrow(|account| account.blocked.contains(&sender.discord_id))
}

async fn me() -> Result<u64, String> {
   current_user().ok_or_else(|| "Discord has not finished signing in".to_owned())
}

async fn login() -> Result<(), String> {
   let user = me().await?;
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
   .map_err(|_| NETWORK_ERROR.to_owned())?;
   let failed = || "An error occured while authorizing".to_owned();
   let text = String::from_utf8_lossy(&response.body).into_owned();
   let value = sunbird::plugin::json::Value::parse(&text).ok_or_else(failed)?;
   let success = value.get("success").and_then(|field| field.boolean());
   let token = value.get("token").and_then(|field| field.text());
   let message = value.get("message").and_then(|field| field.text());
   if success == Some(false) || token.is_none() {
      return Err(message.unwrap_or_else(failed));
   }
   // Nobody can tell which of the two accounts Discord authorized.
   if current_user() != Some(user) {
      return Err("You switched accounts while logging in, log in again".to_owned());
   }
   set_storage_token(user, token.as_deref().unwrap_or_default());
   say(ToastKind::Success, "Successfully logged in!");
   forget_login();
   reload_shown().await;
   Ok(())
}

async fn login_and_tell() {
   if let Err(err) = login().await
      && err != DECLINED
   {
      say(ToastKind::Critical, &err);
   }
}

/// Whether the account is logged in, and says so when it isn't.
fn has_token() -> bool {
   let live = !token().is_empty();
   if !live {
      say(
         ToastKind::Critical,
         "You must be logged in to perform this action!",
      );
   }
   live
}

/// The texts of the first column of what `query` finds in the client's cache.
async fn cached(query: &str, args: Vec<String>) -> Vec<String> {
   match sql(query.to_owned(), args).await {
      Ok(found) => {
         found
            .rows
            .into_iter()
            .filter_map(|row| {
               match row.into_iter().next()? {
                  Cell::Text(text) => Some(text),
                  Cell::Integer(number) => Some(number.to_string()),
                  _ => None,
               }
            })
            .collect()
      },
      Err(err) => {
         write(Level::Info, &format!("the cache: {err}"));
         Vec::new()
      },
   }
}

/// Loads the page of `user`'s reviews that is open, or with `card` just what
/// their profile shows, unless more came in meanwhile.
async fn load(user: u64, card: bool) -> Result<(), String> {
   if !card {
      claim_token().await;
   }
   for _ in 0..3 {
      let session = Session::now();
      let (page, rating, votes) = fetch(user, card).await?;
      if session.ended() {
         continue;
      }
      PROFILES.with_borrow_mut(|profiles| {
         let known = profiles.entry(user).or_default();
         if card && known.page.is_some() {
            return;
         }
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
   // The client keeps everyone the account knows, so none at all is a cache
   // without them.
   let relations = cached(
      "SELECT json_extract(CAST(v AS TEXT), '$.type') || ':' || COALESCE(json_extract(CAST(v AS \
       TEXT), '$.user_id'), json_extract(CAST(v AS TEXT), '$.id')) FROM relationships",
      Vec::new(),
   )
   .await;
   if !relations.is_empty() {
      let kind = format!("{BLOCKED}:");
      let blocked = relations
         .iter()
         .filter_map(|relation| Some(relation.strip_prefix(&kind)?.to_owned()))
         .collect::<HashSet<_>>();
      BLOCKS.set(Some((me, now(), blocked.clone())));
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
   card: bool,
) -> Result<(ReviewsPage, Option<f64>, Option<HashMap<u64, bool>>), String> {
   let offset =
      PROFILES.with_borrow(|profiles| profiles.get(&user).map(|known| known.offset).unwrap_or(0));
   let mut flags = 0;
   if settings_flag("disableAds") {
      flags |= 1;
   }
   if !settings_flag("showWarning") {
      flags |= 2;
   }
   let (mut page, failed) = fetch_page(&format!(
      "/users/{user}/reviews?flags={flags}&offset={offset}"
   ))
   .await;
   if !card && settings_flag("hideBlockedUsers") && current_user() != Some(user) {
      let blocked = blocked_users().await;
      page
         .reviews
         .retain(|review| !blocked.contains(&review.sender.discord_id));
   }
   // ReviewDB's own notes go first.
   page.reviews.sort_by_key(|review| !is_system(review));
   if failed || card {
      // Without votes the next look loads it all again.
      return Ok((page, None, None));
   }
   // Only the phones' page shows it.
   let rating = if on_desktop() {
      RatingReply::default()
   } else {
      call(
         &format!("/users/{user}/rating"),
         sunbird::plugin::http::Method::Get,
         None,
      )
      .await
      .unwrap_or_default()
   };
   let votes = if token().is_empty() || page.reviews.is_empty() {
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

/// The reviews at `path`, or when that fails, which is told too, a note that
/// says why.
async fn fetch_page(path: &str) -> (ReviewsPage, bool) {
   let answer = request(path, sunbird::plugin::http::Method::Get, None, "").await;
   let status = answer.as_ref().map_or(0, |(status, _)| *status);
   let page = answer
      .ok()
      .filter(|_| (200..300).contains(&status))
      .and_then(|(_, value)| ReviewsPage::from_json(value?));
   if let Some(page) = page {
      return (page, false);
   }
   let why = if status == 429 {
      "You are sending requests too fast. Wait a few seconds and try again."
   } else {
      "An Error occured while fetching reviews. Please try again later."
   };
   say(ToastKind::Critical, why);
   let note = Review {
      id:        0,
      sender:    Sender {
         discord_id:    SYSTEM_SENDER.to_owned(),
         username:      "ReviewDB".to_owned(),
         profile_photo: Some(SYSTEM_PHOTO.to_owned()),
         badges:        Vec::new(),
      },
      comment:   why.to_owned(),
      type_:     SYSTEM,
      score:     0.0,
      timestamp: 0,
   };
   (
      ReviewsPage {
         reviews:       vec![note],
         review_count:  Some(0),
         has_next_page: Some(false),
         opted_out:     Some(false),
      },
      true,
   )
}

/// The day of `timestamp` here, like `12/25/2025`.
fn date(timestamp: u64) -> String {
   let Some((_, [year, month, day], _)) = moment(timestamp) else {
      return String::new();
   };
   format!("{month}/{day}/{year}")
}

/// When a review was left in full, like Saturday, December 27, 2026 at 4:58 PM.
fn long_date(timestamp: u64) -> Option<String> {
   const WEEK: [&str; 7] = [
      "Thursday",
      "Friday",
      "Saturday",
      "Sunday",
      "Monday",
      "Tuesday",
      "Wednesday",
   ];
   const MONTHS: [&str; 12] = [
      "January",
      "February",
      "March",
      "April",
      "May",
      "June",
      "July",
      "August",
      "September",
      "October",
      "November",
      "December",
   ];
   let (days, [year, month, day], minutes) = moment(timestamp)?;
   let (hour, minute) = (minutes / 60, minutes % 60);
   Some(format!(
      "{}, {} {day}, {year} at {}:{minute:02} {}",
      WEEK[days.rem_euclid(7) as usize],
      MONTHS[(month - 1) as usize],
      (hour + 11) % 12 + 1,
      if hour < 12 { "AM" } else { "PM" }
   ))
}

/// The user's day since 1970 at `timestamp`, that day's year, month and day,
/// and the minute of it.
fn moment(timestamp: u64) -> Option<(i64, [i64; 3], i64)> {
   if timestamp == 0 {
      return None;
   }
   let ms = if timestamp > 100_000_000_000 {
      timestamp
   } else {
      timestamp * 1000
   };
   let here = ms as i64 + i64::from(local_offset(ms).unwrap_or(0)) * 1000;
   let days = here.div_euclid(86_400_000);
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
   Some((days, [year, month, day], here.rem_euclid(86_400_000) / 60_000))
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
      say(ToastKind::Critical, &err);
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
            let (report, block, delete) = allowed(user, review);
            let block_label = if is_blocked(&review.sender) {
               "Unblock user"
            } else {
               "Block user"
            };
            for (on, label, action) in [
               (report, "Report Review", Action::Report(user, review.clone())),
               (block, block_label, Action::Block(user, review.clone())),
               (delete, "Delete Review", Action::Delete(user, review.clone())),
            ] {
               if on
                  && let Ok(button) =
                     button_node(label, ButtonStyle::Danger, false, register(action))
               {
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
      say(ToastKind::Critical, &err);
   }
}

async fn refresh(user: u64) {
   let not_loaded =
      PROFILES.with_borrow(|profiles| {
         profiles
            .get(&user)
            .is_none_or(|known| !known.loaded || known.load_error.is_some())
      });
   if not_loaded && let Err(err) = load(user, false).await {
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
   let known = cached(
      "SELECT COALESCE(json_extract(CAST(v AS TEXT), '$.properties.name'), \
       json_extract(CAST(v AS TEXT), '$.name')) FROM guilds WHERE k = ? LIMIT 1",
      vec![format!("{guild:020}")],
   )
   .await;
   let name = match known.into_iter().next() {
      Some(name) => name,
      None => {
         let Ok(response) = discord_get(format!("/guilds/{guild}")).await else {
            return;
         };
         sunbird::plugin::json::Value::parse(&response.body)
            .and_then(|value| value.get("name")?.text())
            .unwrap_or_else(|| "Server".to_owned())
      },
   };
   PROFILES.with_borrow_mut(|profiles| profiles.entry(guild).or_default().name = Some(name));
}

/// The name of `user` as the client has it, else as their profile does, since
/// Discord refuses `/users/{id}`.
async fn profile_name(user: u64) -> Option<String> {
   let known = cached(
      "SELECT json_extract(CAST(v AS TEXT), '$.username') FROM users WHERE k = ? LIMIT 1",
      vec![format!("{user:020}")],
   )
   .await;
   if let Some(name) = known.into_iter().find(|name| !name.is_empty()) {
      return Some(name);
   }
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

/// Says what ReviewDB answered, if anything, and whether it did what it was
/// asked.
fn told(reply: Result<Reply, String>) -> bool {
   match reply {
      Ok(reply) => {
         if let Some(message) = reply.message.filter(|message| !message.is_empty()) {
            say(ToastKind::Message, &message);
         }
         true
      },
      Err(err) => {
         say(ToastKind::Critical, &err);
         false
      },
   }
}

/// Loads the reviews of `user` again.
async fn reload(user: u64) {
   PROFILES.with_borrow_mut(|profiles| {
      let known = profiles.entry(user).or_default();
      known.loaded = false;
   });
   refresh(user).await;
}

async fn submit_async(user: u64, comment: &str) {
   let text = comment.trim();
   if token().is_empty() {
      say(
         ToastKind::Critical,
         "Please authorize to add a review.",
      );
      login_and_tell().await;
      return;
   }
   if text.is_empty() {
      return;
   }
   let body = CommentBody {
      userid:  user.to_string(),
      comment: text.to_owned(),
   }
   .to_json();
   let reply = call::<Reply>(
      &format!("/users/{user}/reviews"),
      sunbird::plugin::http::Method::Put,
      Some(&body),
   )
   .await;
   if !told(reply) {
      return;
   }
   DRAFTS.with_borrow_mut(|drafts| {
      if drafts.get(&user).is_some_and(|draft| draft.trim() == text) {
         drafts.remove(&user);
      }
   });
   reload(user).await;
}

async fn page(user: u64, offset: u32) {
   let previous = PROFILES.with_borrow_mut(|profiles| {
      let known = profiles.entry(user).or_default();
      std::mem::replace(&mut known.offset, offset)
   });
   if let Err(err) = load(user, false).await {
      PROFILES.with_borrow_mut(|profiles| {
         let known = profiles.entry(user).or_default();
         known.offset = previous;
         known.load_error = Some(err);
      });
   }
   render(user);
}

async fn vote(user: u64, review: &Review, up: bool) {
   let id = review.id;
   if VOTING.with_borrow(|voting| voting.contains(&id)) {
      return;
   }
   if is_mine(review) {
      say(
         ToastKind::Critical,
         "You cannot vote on your own review.",
      );
      return;
   }
   if token().is_empty() {
      say(
         ToastKind::Critical,
         "Please authorize to vote on reviews.",
      );
      login_and_tell().await;
      return;
   }
   let current = PROFILES.with_borrow(|profiles| {
      profiles
         .get(&user)?
         .votes
         .as_ref()?
         .get(&id)
         .copied()
   });
   let next = (current != Some(up)).then_some(up);
   let path = format!("/reviews/{id}/vote");
   let session = Session::now();
   VOTING.with_borrow_mut(|voting| voting.insert(id));
   let reply = match next {
      Some(is_upvote) => {
         let body = VoteBody { is_upvote }.to_json();
         call::<Reply>(&path, sunbird::plugin::http::Method::Post, Some(&body)).await
      },
      None => call::<Reply>(&path, sunbird::plugin::http::Method::Delete, None).await,
   };
   VOTING.with_borrow_mut(|voting| voting.remove(&id));
   if let Err(err) = reply {
      say(ToastKind::Critical, &err);
      return;
   }
   if session.ended() {
      return;
   }
   let worth = |vote: Option<bool>| {
      match vote {
         Some(true) => 1.0,
         Some(false) => -1.0,
         None => 0.0,
      }
   };
   let score = PROFILES.with_borrow_mut(|profiles| {
      let known = profiles.get_mut(&user)?;
      let votes = known.votes.get_or_insert_default();
      match next {
         Some(up) => votes.insert(id, up),
         None => votes.remove(&id),
      };
      let review = known
         .page
         .as_mut()?
         .reviews
         .iter_mut()
         .find(|review| review.id == id)?;
      review.score += worth(next) - worth(current);
      Some(review.score)
   });
   if on_desktop() {
      if let Some(score) = score {
         desktop::voted(id, score, next);
      }
   } else {
      render(user);
   }
}

/// Whether the user agrees, and is still the account that was asked.
async fn confirm(message: &str, yes: &str) -> bool {
   let session = Session::now();
   let options = vec![
      UiChoice {
         label:  yes.to_owned(),
         icon:   None,
         danger: false,
      },
      UiChoice {
         label:  "Nevermind".to_owned(),
         icon:   None,
         danger: false,
      },
   ];
   let title = Some("Are you sure?".to_owned());
   choose(title, Some(message.to_owned()), options).await == Some(0) && !session.ended()
}

async fn report(review: &Review) {
   if !has_token() || !confirm("Do you really want to report this review?", "Report").await {
      return;
   }
   let body = ReviewIdBody {
      reviewid: review.id,
   }
   .to_json();
   told(call::<Reply>("/reports", sunbird::plugin::http::Method::Put, Some(&body)).await);
}

/// Has ReviewDB `block` or `unblock` who has the id `discord_id`.
async fn patch_block(action: &str, discord_id: &str) -> bool {
   let body = ActionBody {
      action:     action.to_owned(),
      discord_id: discord_id.to_owned(),
   }
   .to_json();
   let session = Session::now();
   let reply = call::<Reply>("/blocks", sunbird::plugin::http::Method::Patch, Some(&body)).await;
   if let Err(err) = reply {
      say(ToastKind::Critical, &err);
      return false;
   }
   if session.ended() {
      return false;
   }
   say(
      ToastKind::Success,
      &format!("Successfully {action}ed user"),
   );
   ACCOUNT.with_borrow_mut(|account| {
      if action == "block" {
         account.blocked.insert(discord_id.to_owned());
      } else {
         account.blocked.remove(discord_id);
      }
   });
   keep_account();
   true
}

async fn block(user: u64, review: &Review) {
   const ASK: &str = "Do you really want to block this user? They will be unable to leave further \
                      reviews on your profile. You can unblock users in the plugin settings.";
   if !has_token() {
      return;
   }
   let action = if is_blocked(&review.sender) {
      "unblock"
   } else if confirm(ASK, "Block").await {
      "block"
   } else {
      return;
   };
   if patch_block(action, &review.sender.discord_id).await {
      render(user);
   }
}

async fn delete_review(user: u64, review: &Review) {
   if !has_token() || !confirm("Do you really want to delete this review?", "Delete").await {
      return;
   }
   let body = ReviewIdBody {
      reviewid: review.id,
   }
   .to_json();
   let path = format!("/users/{}/reviews", review.id);
   let reply = call::<Reply>(&path, sunbird::plugin::http::Method::Delete, Some(&body)).await;
   if told(reply) {
      reload(user).await;
   }
}

/// Everyone the account blocked on ReviewDB.
async fn fetch_blocks() -> Vec<Sender> {
   match answer("/blocks", sunbird::plugin::http::Method::Get, None).await {
      Ok(reply) => {
         let list = reply.get("users").unwrap_or(reply);
         Vec::<Sender>::from_json(list).unwrap_or_default()
      },
      Err(err) => {
         say(ToastKind::Critical, &err);
         Vec::new()
      },
   }
}

async fn show_blocks() {
   const LOGGED_OUT: &str = "You are not logged into ReviewDB!";
   const NOBODY: &str = "No blocked users.";
   let session = Session::now();
   let logged_in = !token().is_empty();
   let users = if logged_in {
      fetch_blocks().await
   } else {
      Vec::new()
   };
   if session.user != current_user() {
      return;
   }
   let empty = if logged_in { NOBODY } else { LOGGED_OUT };
   if on_desktop() {
      if let Err(err) = desktop::show_blocks(&users, empty) {
         say(ToastKind::Critical, &err);
      }
      return;
   }
   if users.is_empty() {
      toast(empty);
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
   let title = Some("Blocked Users".to_owned());
   let picked = choose(title, Some("Unblock user".to_owned()), options).await;
   if let Some(user) = picked.and_then(|index| users.get(index as usize))
      && !session.ended()
   {
      patch_block("unblock", &user.discord_id).await;
   }
}

/// `text` as `encodeURIComponent` writes it.
fn escaped(text: &str) -> String {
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

fn visit(url: &str) {
   if let Err(err) = open_url(url) {
      write(Level::Warn, &format!("opening a page: {}", err.name()));
   }
}

async fn check_inbox() {
   if token().is_empty() {
      return;
   }
   load_account();
   let session = Session::now();
   let reply =
      match call::<MeReply>("/users", sunbird::plugin::http::Method::Post, None).await {
         Ok(reply) => reply,
         Err(err) => {
            say(ToastKind::Critical, &err);
            return;
         },
      };
   if session.ended() {
      return;
   }
   ACCOUNT.set(Account {
      admin:   reply.type_ == Some(ADMIN),
      blocked: reply.blocked.unwrap_or_default().into_iter().collect(),
   });
   keep_account();
   let last = storage::get("lastReviewId")
      .and_then(|json| u64::parse(&json))
      .unwrap_or(0);
   if settings_flag("notify")
      && let Some(last_review_id) = reply.last_review_id
      && last_review_id > last
   {
      let _ = storage::set("lastReviewId", &last_review_id.to_json());
      if last != 0 {
         say(
            ToastKind::Message,
            "You have new reviews on your profile!",
         );
      }
   }
   if let Some(notice) = reply.notification {
      let _ = call::<Reply>(
         &format!("/notifications?id={}", notice.id),
         sunbird::plugin::http::Method::Patch,
         None,
      )
      .await;
      let labels = if notice.type_ == Some(BAN) {
         &["Ok", "Appeal"][..]
      } else {
         &["OK"][..]
      };
      let options = labels
         .iter()
         .map(|label| {
            UiChoice {
               label:  (*label).to_owned(),
               icon:   None,
               danger: false,
            }
         })
         .collect();
      if choose(Some(notice.title), Some(notice.content), options).await == Some(1)
         && !session.ended()
      {
         visit(&format!(
            "{SITE}/api/redirect?token={}&page=dashboard%2Fappeal",
            escaped(&token())
         ));
      }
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

fn has_opted_out(user: u64) -> bool {
   PROFILES.with_borrow(|profiles| {
      profiles
         .get(&user)
         .and_then(|known| known.page.as_ref()?.opted_out)
         .unwrap_or(false)
   })
}

/// `sender`'s own picture, or Discord's for them.
fn face(sender: &Sender) -> String {
   sender
      .profile_photo
      .clone()
      .filter(|url| url.starts_with("https://"))
      .unwrap_or_else(|| {
         format!(
            "https://cdn.discordapp.com/embed/avatars/{}.png",
            (sender.discord_id.parse::<u64>().unwrap_or_default() >> 22) % 6
         )
      })
}

/// The `buttons` answer for the profile in `payload`: the original's card with
/// up to four of who left a review, the last under how many more did.
fn profile_buttons(payload: &str) -> Option<String> {
   const FACES: usize = 4;
   let user = sunbird::plugin::json::Value::parse(payload)?
      .get("user")?
      .text()?
      .parse::<u64>()
      .ok()?;
   let known = PROFILES.with_borrow(|profiles| {
      let page = profiles.get(&user)?.page.as_ref()?;
      let count = page.review_count.unwrap_or(page.reviews.len() as u32);
      let faces = page
         .reviews
         .iter()
         .filter(|review| review.id != 0)
         .take(FACES)
         .map(|review| face(&review.sender))
         .collect::<Vec<_>>();
      Some((count, faces))
   });
   if known.is_none() {
      defer(COUNT_TAG, user);
   }
   let (count, faces) = known.unwrap_or_default();
   let mut look = String::new();
   if has_opted_out(user) {
      look.push_str(r#","disabled":true"#);
   }
   if count == 0 {
      let note = if has_opted_out(user) {
         "User opted out"
      } else {
         "No reviews yet"
      };
      look.push_str(&format!(r#","note":"{note}""#));
   } else {
      look.push_str(&format!(r#","images":{}"#, faces.to_json()));
      if count as usize > FACES && faces.len() == FACES {
         look.push_str(&format!(r#","more":"+{}""#, count - 3));
      }
   }
   Some(format!(
      r#"[{{"id":"{BUTTON}","label":"User Reviews","place":"card"{look}}}]"#
   ))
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

fn field(key: &str, title: &str, description: &str, kind: FieldKind) -> Field {
   Field {
      key: key.to_owned(),
      title: title.to_owned(),
      description: (!description.is_empty()).then(|| description.to_owned()),
      kind,
   }
}

fn switch(key: &str, title: &str, description: &str, default: bool) -> Field {
   let kind = Kind::Switch(SwitchSpec {
      default,
      holds: None,
   });
   field(key, title, description, FieldKind::Basic(kind))
}

/// Buttons side by side on Desktop, each looking like its last word says.
fn buttons(row: &str, all: &[(&str, &str, &str)]) -> Vec<Field> {
   let desktop = on_desktop();
   let notice = field(&format!("row:{row}"), "", "", FieldKind::Notice(false));
   desktop
      .then_some(notice)
      .into_iter()
      .chain(all.iter().map(|(key, title, look)| {
         let look = if desktop { look } else { "" };
         field(key, title, look, FieldKind::Basic(Kind::Button(None)))
      }))
      .collect()
}

/// The original's settings in its order, then those only this port has.
fn update_settings() {
   let mut account = vec![("login", "Authorize with ReviewDB", "primary medium")];
   if !token().is_empty() {
      account.push(("logout", "Log out", "medium"));
   }
   let mut page = buttons("account", &account);
   page.extend([
      switch(
         "notify",
         "Notify Reviews",
         "Notify about new reviews on startup",
         true,
      ),
      switch(
         "showWarning",
         "Show Warning",
         "Display warning to be respectful at the top of the reviews list",
         true,
      ),
      switch(
         "hideTimestamps",
         "Hide Timestamps",
         "Hide timestamps on reviews",
         false,
      ),
      switch(
         "hideBlockedUsers",
         "Hide Blocked Users",
         "Hide reviews from blocked users. Your own profile always shows every review.",
         true,
      ),
   ]);
   page.extend(buttons("manage", &[
      ("blocks", "Manage Blocked Users", "primary medium"),
      (
         "support",
         "Support ReviewDB development",
         "positive medium",
      ),
   ]));
   page.extend(buttons("links", &[
      ("website", "ReviewDB website", "medium"),
      ("server", "ReviewDB Support Server", "medium"),
   ]));
   page.extend(buttons("mine", &[("mine", "View my reviews", "medium")]));
   page.extend([
      switch("disableAds", "Hide ReviewDB ads", "", false),
      field(
         "token",
         "Manual token (advanced)",
         "Only enter a token if you can't log in with Discord.",
         FieldKind::Basic(Kind::Secret(String::new())),
      ),
   ]);
   define_page(&page);
}

/// Carries over the switch that hid the warning, the other way around from the
/// original's that shows it.
fn move_warning() {
   const MOVED: &str = "warningMoved";
   const OLD: &str = "disableWarnings";
   if storage::get(MOVED).is_some() {
      return;
   }
   // A saved value is readable only once its setting is defined.
   define_page(&[switch(OLD, "Hide ReviewDB warnings", "", false)]);
   let hidden = settings_flag(OLD);
   update_settings();
   if hidden && !set_setting("showWarning", &SettingValue::Switch(false)) {
      return;
   }
   let _ = storage::set(MOVED, "true");
}

struct ReviewDb;

#[sunbird_sdk::plugin(
   grants: [discord_write, gateway, http, surfaces],
   description: "Review other users (Adds a new settings to profiles)",
   version: "0.3.5-cc.4",
   author: "mantikafasi, V",
// A component that imports what the loader lacks doesn't load at all.
   min_sunbird: "2026.12.25.1200",
)]
impl Plugin for ReviewDb {
   async fn init() -> Result<(), String> {
      move_warning();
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
      load_account();
      defer(INBOX_TAG, 0);
      Ok(())
   }

   async fn account_switched(_user: u64) {
      BLOCKS.take();
      // It lists who the other account blocked.
      desktop::close_blocks(None);
      load_account();
      forget_login();
   }

   async fn setting_changed(key: String, value: SettingValue) {
      if matches!(
         key.as_str(),
         "disableAds" | "showWarning" | "hideBlockedUsers"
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
            delete_token();
         }
         storage::delete("ignorePastedToken");
         forget_login();
         reload_shown().await;
      }
   }

   async fn setting_pressed(key: String) {
      match key.as_str() {
         "login" => login_and_tell().await,
         "logout" => {
            logout("Logged out of ReviewDB");
            reload_shown().await;
         },
         "blocks" => show_blocks().await,
         "support" => visit(SPONSOR),
         "website" => {
            let token = token();
            if token.is_empty() {
               visit(SITE);
            } else {
               visit(&format!(
                  "{SITE}/api/redirect?token={}",
                  escaped(&token)
               ));
            }
         },
         "server" => visit(SUPPORT_SERVER),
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
      if tag == INBOX_TAG {
         claim_token().await;
         sleep(INBOX_WAIT_MS).await;
         if me().await.is_ok() {
            check_inbox().await;
         }
         return;
      }
      if tag != COUNT_TAG {
         return;
      }
      let loaded = PROFILES.with_borrow(|profiles| profiles.get(&id).is_some_and(|known| known.page.is_some()));
      if !loaded && load(id, true).await.is_ok() {
         refresh_profile(id);
      }
   }

   fn surface_filter(tag: u32, _area: String, kind: String, payload: String) -> Option<String> {
      if tag != PROFILE_TAG {
         return None;
      }
      if kind == ProfileKind::OverflowRows.name() {
         return Some(format!(
            r#"[{{"id":"{OVERFLOW_ROW}","label":"View Reviews","icon":"WindowLaunch"}}]"#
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
      let mouse = payload.get("mouse").and_then(|mouse| mouse.text());
      if mouse.is_some_and(|mouse| mouse != "left") {
         return;
      }
      let user = payload
         .get("user")
         .and_then(|user| user.text())
         .and_then(|user| user.parse().ok());
      if let Some(user) = user
         && (what.as_deref() == Some("overflow") || !has_opted_out(user))
      {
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
               Some(Action::Report(_user, review)) => report(&review).await,
               Some(Action::Block(user, review)) => block(user, &review).await,
               Some(Action::Page(user, offset)) => page(user, offset).await,
               Some(Action::Send(user)) => {
                  let text = DRAFTS.with_borrow(|drafts| drafts.get(&user).cloned());
                  submit_async(user, &text.unwrap_or_default()).await;
               },
               Some(Action::Login(_user)) => {
                  say(
                     ToastKind::Message,
                     "Opening authorization window...",
                  );
                  login_and_tell().await;
               },
               Some(Action::Profile(user)) => {
                  // So the dialog doesn't cover the profile.
                  desktop::close();
                  visit(&format!("discord://-/users/{user}"));
               },
               Some(Action::Expand(review)) => desktop::expand(review),
               Some(Action::Link(url)) => visit(&url),
               Some(Action::Blocks) => show_blocks().await,
               Some(Action::Unblock(id)) => desktop::unblock(&id).await,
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
