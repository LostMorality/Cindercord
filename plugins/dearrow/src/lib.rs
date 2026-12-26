use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::{
      BTreeMap,
      HashMap,
      hash_map,
   },
};

use sunbird::plugin::{
   discord::{
      Method,
      Request as DiscordRequest,
      Response,
      Route,
   },
   discord_write::intercept_responses,
   entities::{
      Body,
      Embed,
      Message,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
   },
   http::{
      Method as HttpMethod,
      Request as HttpRequest,
   },
   log::{
      Level,
      write,
   },
   rewrite::enqueue_update,
   settings::{
      Kind,
      Spec,
      SwitchSpec,
      Value,
      define,
      get,
      set,
   },
   storage,
   stores::find_message,
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Icon,
   ui::{
      Choice,
      HoverAction,
      HoverButton,
      add_hover_button,
   },
};
use sunbird_sdk::{
   Api,
   DecorationPart,
   DecorationParts,
   DecorationsKind,
   DecorationsOp,
   Event,
   Pin,
   PinLayer,
   PinPlace,
   Surface,
   pin_ids,
};

/// The rings of the same mark, outermost first, as `(shape, color, gray)`:
/// the last is what the original's `grayscale(1)` makes of the color.
const RINGS: [(&str, &str, &str); 3] = [
   (
      "M36 18.302c0 4.981-2.46 9.198-5.655 12.462s-7.323 5.152-12.199 5.152s-9.764-1.112-12.959-4.376S0 23.283 0 18.302s2.574-9.38 5.769-12.644S13.271 0 18.146 0s9.394 2.178 12.589 5.442C33.931 8.706 36 13.322 36 18.302z",
      "#1213bd",
      "#1f1f1f",
   ),
   (
      "M30.394 18.41c0 3.469-1.143 6.866-3.416 9.138s-5.67 2.929-9.138 2.929s-6.374-1.147-8.647-3.42s-3.587-5.178-3.587-8.647s.942-6.746 3.214-9.02s5.551-3.951 9.02-3.951s6.493 1.932 8.766 4.205s3.788 5.297 3.788 8.766z",
      "#88c9f9",
      "#bfbfbf",
   ),
   (
      "M23.958 17.818c0 3.154-2.645 5.808-5.799 5.808s-5.6-2.654-5.6-5.808s2.446-5.721 5.6-5.721s5.799 2.568 5.799 5.721z",
      "#0a62a5",
      "#545454",
   ),
];
/// How far the button is from the top and the right of its embed.
const INSET: f32 = 12.0;
const RESTORE: &str = "This embed has been dearrowed, click to restore";
const DEARROW: &str = "Click to dearrow";

/// Equicord's Dearrow mark in one color, its rings cut out.
const ICON: &str = concat!(
   r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 36 36"><path fill="#000" "##,
   r##"fill-rule="evenodd" d=""##,
   "M36 18.302c0 4.981-2.46 9.198-5.655 12.462s-7.323 5.152-12.199 \
    5.152s-9.764-1.112-12.959-4.376S0 ",
   "23.283 0 18.302s2.574-9.38 5.769-12.644S13.271 0 18.146 0s9.394 2.178 12.589 5.442C33.931 \
    8.706 ",
   "36 13.322 36 18.302z",
   "M30.394 18.41c0 3.469-1.143 6.866-3.416 9.138s-5.67 2.929-9.138 2.929s-6.374-1.147-8.647-3.42",
   "s-3.587-5.178-3.587-8.647s.942-6.746 3.214-9.02s5.551-3.951 9.02-3.951s6.493 1.932 8.766 4.205",
   "s3.788 5.297 3.788 8.766z",
   "M23.958 17.818c0 3.154-2.645 5.808-5.799 5.808s-5.6-2.654-5.6-5.808s2.446-5.721 5.6-5.721",
   "s5.799 2.568 5.799 5.721z",
   r##""/></svg>"##,
);

const REPLACE_ELEMENTS: &str = "replaceElements";
const BY_DEFAULT: &str = "dearrowByDefault";
/// The switches older versions had in place of the list.
const OLD_TITLES: &str = "titles";
const OLD_THUMBNAILS: &str = "thumbnails";
const MOVED: &str = "moved-switches";
/// Messages whose embeds the button can switch.
const MAX_SHOWN: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Elements {
   #[choice(value = "all", label = "Everything (Titles & Thumbnails)")]
   All,
   #[choice(value = "titles", label = "Titles")]
   Titles,
   #[choice(value = "thumbnails", label = "Thumbnails")]
   Thumbnails,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "hideButton",
      title = "Hide Button",
      description = "Hides the Dearrow button from YouTube embeds",
      default = false
   )]
   hide_button:      bool,
   #[setting(
      key = "replaceElements",
      title = "Replace Elements",
      description = "Choose which elements of the embed will be replaced",
      default = Elements::All
   )]
   replace_elements: Elements,
   #[setting(
      key = "dearrowByDefault",
      title = "Dearrow By Default",
      description = "Dearrow videos automatically",
      default = true
   )]
   by_default:       bool,
}

/// Carries the two switches of older versions over to the list, once.
fn move_old() {
   if storage::get(MOVED).is_some() {
      return;
   }
   // Only settings on the page can be read.
   define(&[OLD_TITLES, OLD_THUMBNAILS].map(|key| {
      Spec {
         key:         key.to_owned(),
         title:       String::new(),
         description: None,
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      }
   }));
   let on = |key: &str| !matches!(get(key), Value::Switch(false));
   let old = (on(OLD_TITLES), on(OLD_THUMBNAILS));
   Options::define();
   let kept = match old {
      (true, true) => true,
      (true, false) => set(REPLACE_ELEMENTS, &Value::Text("titles".to_owned())),
      (false, true) => set(REPLACE_ELEMENTS, &Value::Text("thumbnails".to_owned())),
      (false, false) => set(BY_DEFAULT, &Value::Switch(false)),
   };
   if kept && let Err(err) = storage::set(MOVED, "true") {
      write(Level::Warn, &format!("old settings: {}", err.name()));
   }
}

#[derive(sunbird_sdk::FromJson)]
struct Branding {
   #[json(default)]
   titles:     Vec<CrowdTitle>,
   #[json(default)]
   thumbnails: Vec<CrowdThumbnail>,
}

#[derive(sunbird_sdk::FromJson)]
struct CrowdTitle {
   title: String,
   votes: i64,
}

#[derive(sunbird_sdk::FromJson)]
struct CrowdThumbnail {
   /// Seconds into the video, fractional.
   timestamp: Option<f64>,
   votes:     i64,
}

impl CrowdThumbnail {
   fn url(&self, video_id: &VideoId) -> Option<String> {
      let timestamp = self.timestamp?;
      Some(format!(
         "https://dearrow-thumb.ajay.app/api/v1/getThumbnail?videoID={}&time={timestamp}",
         video_id.0
      ))
   }
}

impl Branding {
   /// DeArrow lists the best first, and one voted below zero is not used.
   fn best_title(&self) -> Option<&CrowdTitle> {
      self.titles.first().filter(|entry| entry.votes >= 0)
   }

   fn best_thumbnail(&self) -> Option<&CrowdThumbnail> {
      self.thumbnails.first().filter(|entry| entry.votes >= 0)
   }
}

#[derive(Default, Clone)]
struct Replacement {
   title:     Option<String>,
   thumbnail: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct VideoId(String);

impl VideoId {
   /// The YouTube video `embed` plays. An embed that says it is anything but a
   /// video, like a bot's card linking one, is left alone.
   fn of(embed: &Embed) -> Option<Self> {
      if embed.kind().is_some_and(|kind| kind != "video") {
         return None;
      }
      let player = embed.video().and_then(|video| video.url());
      match player {
         Some(url) => {
            let id = url
               .strip_prefix("https://www.youtube.com/embed/")?
               .get(..11)?;
            Some(Self(id.to_owned()))
         },
         None => Self::from_url(&embed.url()?),
      }
   }

   fn from_url(url: &str) -> Option<Self> {
      let lower = url.to_ascii_lowercase();
      let (after, watch) = if let Some(at) = lower.find("youtube.com/watch") {
         (at + "youtube.com/watch".len(), true)
      } else if let Some(at) = lower.find("youtube.com/shorts/") {
         (at + "youtube.com/shorts/".len(), false)
      } else {
         let at = lower.find("youtu.be/")?;
         (at + "youtu.be/".len(), false)
      };
      let rest = url.get(after..)?;
      let id = if watch {
         let query = rest.strip_prefix('?').unwrap_or(rest);
         let at = query.find("v=")?;
         let rest = &query[at + 2..];
         let end = rest.find(['&', '?', '#', '/']).unwrap_or(rest.len());
         &rest[..end]
      } else {
         let end = rest.find(['?', '#', '/']).unwrap_or(rest.len());
         &rest[..end]
      };
      (id.len() == 11).then(|| Self(id.to_owned()))
   }
}

fn strip_gt(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   let mut before = None::<char>;
   let mut chars = text.chars().peekable();
   while let Some(letter) = chars.next() {
      let arrow = letter == '>'
         && before.is_none_or(char::is_whitespace)
         && chars.peek().is_some_and(|next| !next.is_whitespace());
      if !arrow {
         out.push(letter);
      }
      before = Some(letter);
   }
   out
}

/// One part of an embed, as it came and as DeArrow has it.
struct Swap {
   original:  String,
   dearrowed: String,
}

impl Swap {
   fn pick(&self, dearrowed: bool) -> &str {
      if dearrowed {
         &self.dearrowed
      } else {
         &self.original
      }
   }
}

struct Shown {
   dearrowed: bool,
   title:     Option<Swap>,
   thumbnail: Option<Swap>,
}

impl Shown {
   /// Draws the embed dearrowed or as it came, and tells whether that changed
   /// it.
   fn draw(&self, embed: &Embed, dearrowed: bool) -> bool {
      let mut changed = false;
      if let Some(swap) = &self.title {
         let title = swap.pick(dearrowed);
         if embed.title().as_deref() != Some(title) {
            changed |= embed.set_title(title).is_ok();
         }
      }
      if let Some(swap) = &self.thumbnail {
         let url = swap.pick(dearrowed);
         if picture(embed).as_deref() != Some(url) {
            changed |= embed.set_thumbnail(url).unwrap_or(false);
         }
      }
      changed
   }
}

/// The YouTube embeds of a message. The button over a message switches all of
/// them, the one on an embed that one.
struct Embeds {
   dearrowed: bool,
   videos:    HashMap<VideoId, Shown>,
   /// The button on each embed, by its place among the message's.
   buttons:   HashMap<usize, Listener>,
   /// The video of each.
   places:    HashMap<usize, VideoId>,
}

fn picture(embed: &Embed) -> Option<String> {
   let media = embed.thumbnail()?;
   media.proxy_url().or_else(|| media.url())
}

struct Cache(HashMap<VideoId, Replacement>);

impl Cache {
   fn get(&self, id: &VideoId) -> Option<Replacement> {
      self.0.get(id).cloned()
   }

   fn insert(&mut self, id: VideoId, replacement: Replacement) {
      if self.0.len() >= 512
         && let Some(oldest) = self.0.keys().next().cloned()
      {
         self.0.remove(&oldest);
      }
      self.0.insert(id, replacement);
   }
}

thread_local! {
   static CACHE: RefCell<Cache> = RefCell::new(Cache(HashMap::new()));
   static HOOKS: RefCell<Option<(Subscription, Subscription, Interceptor)>> = const { RefCell::new(None) };
   static SHOWN: RefCell<BTreeMap<u64, Embeds>> = const { RefCell::new(BTreeMap::new()) };
   /// Whether embeds get a button of their own.
   static ON_EMBEDS: Cell<bool> = const { Cell::new(false) };
   static BUTTONS: RefCell<Vec<HoverAction>> = const { RefCell::new(Vec::new()) };
}

type Interceptor = sunbird::plugin::discord::Interceptor;

async fn lookup(id: &VideoId) -> Replacement {
   if let Some(cached) = CACHE.with_borrow(|cache| cache.get(id)) {
      return cached;
   }
   let branding = match http_fetch(id).await {
      Ok(branding) => branding,
      Err(err) => {
         write(
            Level::Error,
            &format!("Failed to dearrow embed {}: {err}", id.0),
         );
         return Replacement::default();
      },
   };
   let title = branding.best_title().map(|entry| strip_gt(&entry.title));
   let thumbnail = branding.best_thumbnail().and_then(|entry| entry.url(id));
   let replacement = Replacement { title, thumbnail };
   CACHE.with_borrow_mut(|cache| cache.insert(id.clone(), replacement.clone()));
   replacement
}

async fn http_fetch(id: &VideoId) -> Result<Branding, String> {
   let response = sunbird::plugin::http::fetch(HttpRequest {
      method:  HttpMethod::Get,
      url:     format!("https://sponsor.ajay.app/api/branding?videoID={}", id.0),
      headers: vec![],
      body:    None,
   })
   .await?;
   if response.status != 200 {
      return Ok(Branding {
         titles:     vec![],
         thumbnails: vec![],
      });
   }
   let text = String::from_utf8(response.body).map_err(|err| err.to_string())?;
   Branding::parse(&text).ok_or_else(|| "unparseable branding".to_owned())
}

/// The button in the corner of the embed at `index` of `message`.
fn button(message: u64, index: usize, dearrowed: bool) -> Option<Listener> {
   if !ON_EMBEDS.get() {
      return None;
   }
   let shapes = RINGS.map(|(shape, ..)| {
      format!(
         r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 36 36"><path d="{shape}"/></svg>"#
      )
   });
   let icon = [0, 1, 2].map(|ring| {
      let (_, color, gray) = RINGS[ring];
      PinLayer {
         svg:   &shapes[ring],
         color: Some(if dearrowed { color } else { gray }),
      }
   });
   let pin = Pin {
      on: &format!("embed-article-{message}-{index}"),
      place: PinPlace::Over,
      inset: [Some(INSET), Some(INSET), None, None],
      size: Some(24.0),
      icon: &icon,
      tooltip: Some(if dearrowed { RESTORE } else { DEARROW }),
      press: true,
      ..Pin::default()
   };
   listen(
      Hook::OnEmbed.into(),
      Surface::Decorations.name(),
      DecorationsKind::Pin.name(),
      &pin.json(),
   )
   .inspect_err(|err| write(Level::Info, &format!("no Dearrow button: {}", err.name())))
   .ok()
}

/// What the button of `message` last left its embeds as.
fn chosen(message: Option<u64>) -> Option<bool> {
   SHOWN.with_borrow(|shown| Some(shown.get(&message?)?.dearrowed))
}

/// The same of one video of it.
fn chosen_for(message: Option<u64>, video: &VideoId) -> Option<bool> {
   SHOWN.with_borrow(|shown| Some(shown.get(&message?)?.videos.get(video)?.dearrowed))
}

async fn apply(message: Option<u64>, embeds: &[Embed]) -> bool {
   let mut changed = false;
   for (index, embed) in embeds.iter().enumerate() {
      let Some(id) = VideoId::of(embed) else {
         continue;
      };
      let replacement = lookup(&id).await;
      let options = Options::load();
      let elements = options.replace_elements;
      let title = replacement
         .title
         .filter(|_| elements != Elements::Thumbnails);
      let thumbnail = replacement
         .thumbnail
         .filter(|_| elements != Elements::Titles);
      let swap = |now: Option<String>, dearrowed: Option<String>, old: fn(&Shown) -> &Option<Swap>| {
         let (now, dearrowed) = (now?, dearrowed?);
         // An embed drawn dearrowed before no longer says what it was.
         let original = if now == dearrowed {
            SHOWN
               .with_borrow(|shown| {
                  let video = shown.get(&message?)?.videos.get(&id)?;
                  Some(old(video).as_ref()?.original.clone())
               })
               .unwrap_or(now)
         } else {
            now
         };
         Some(Swap {
            original,
            dearrowed,
         })
      };
      let dearrowed = chosen_for(message, &id)
         .or_else(|| chosen(message))
         .unwrap_or(options.by_default);
      let video = Shown {
         dearrowed,
         title:     swap(embed.title(), title, |video| &video.title),
         thumbnail: swap(picture(embed), thumbnail, |video| &video.thumbnail),
      };
      if video.title.is_none() && video.thumbnail.is_none() {
         continue;
      }
      changed |= video.draw(embed, dearrowed);
      if let Some(message) = message {
         SHOWN.with_borrow_mut(|shown| {
            let held = shown.entry(message).or_insert_with(|| {
               Embeds {
                  dearrowed,
                  videos: HashMap::new(),
                  buttons: HashMap::new(),
                  places: HashMap::new(),
               }
            });
            held.places.insert(index, id.clone());
            held.videos.insert(id, video);
            if let hash_map::Entry::Vacant(place) = held.buttons.entry(index)
               && let Some(button) = button(message, index, dearrowed)
            {
               place.insert(button);
            }
            while shown.len() > MAX_SHOWN {
               shown.pop_first();
            }
         });
      }
   }
   changed
}

async fn rebrand(message: &Message) {
   let Ok(copy) = message.detach() else {
      return;
   };
   let embeds = copy.embeds();
   if !apply(copy.id(), &embeds).await {
      return;
   }
   let _ = enqueue_update(&copy);
}

/// Switches the YouTube embeds of `message`, or the one at `only`, between
/// DeArrow's and their own.
fn toggle(message: &Message, only: Option<usize>) {
   let (Some(id), Ok(copy)) = (message.id(), message.detach()) else {
      return;
   };
   SHOWN.with_borrow_mut(|shown| {
      let Some(embeds) = shown.get_mut(&id) else {
         return;
      };
      let list = copy.embeds();
      let pressed = only.and_then(|index| VideoId::of(list.get(index)?));
      let was = pressed
         .as_ref()
         .and_then(|id| embeds.videos.get(id))
         .map_or(embeds.dearrowed, |video| video.dearrowed);
      let dearrowed = !was;
      let mut switched = Vec::new();
      for (index, embed) in list.iter().enumerate() {
         let Some(id) = VideoId::of(embed) else {
            continue;
         };
         if pressed.as_ref().is_some_and(|only| *only != id) {
            continue;
         }
         if let Some(video) = embeds.videos.get(&id) {
            video.draw(embed, dearrowed);
            switched.push((index, id));
         }
      }
      match enqueue_update(&copy) {
         Ok(()) => {
            if pressed.is_none() {
               embeds.dearrowed = dearrowed;
            }
            for (index, video) in switched {
               if let Some(video) = embeds.videos.get_mut(&video) {
                  video.dearrowed = dearrowed;
               }
               if embeds.buttons.contains_key(&index)
                  && let Some(button) = button(id, index, dearrowed)
               {
                  embeds.buttons.insert(index, button);
               }
            }
         },
         Err(err) => {
            write(
               Level::Warn,
               &format!("the embed was not redrawn: {}", err.name()),
            )
         },
      }
   });
}

/// The button of an embed Discord drew, on it, or where the client can't put
/// it there in the bar over its message. There it comes as two, since a
/// button's tooltip can't change.
fn show_button(hidden: bool) {
   ON_EMBEDS.set(!hidden && pins());
   SHOWN.with_borrow_mut(|shown| {
      for (&message, embeds) in shown {
         embeds.buttons.clear();
         let places = embeds.places.iter();
         embeds.buttons.extend(places.filter_map(|(&index, video)| {
            let dearrowed = embeds.videos.get(video)?.dearrowed;
            Some((index, button(message, index, dearrowed)?))
         }));
      }
   });
   if hidden || ON_EMBEDS.get() {
      BUTTONS.take();
      return;
   }
   let buttons = [(Hook::Restore, RESTORE), (Hook::Dearrow, DEARROW)]
   .into_iter()
   .filter_map(|(hook, label)| {
      add_hover_button(hook.into(), &HoverButton {
         row:         Choice {
            label:  label.to_owned(),
            icon:   Some(Icon::Svg(ICON.to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: true,
      })
      .inspect_err(|err| write(Level::Info, &format!("no Dearrow button: {}", err.name())))
      .ok()
   })
   .collect();
   BUTTONS.set(buttons);
}

/// Whether the client puts buttons on embeds.
fn pins() -> bool {
   call(
      Surface::Decorations.name(),
      DecorationsOp::Supports.name(),
      "null",
   )
   .is_ok_and(|parts| DecorationParts::new(parts).has(DecorationPart::Pins))
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Messages,
   OnEmbed,
   Restore,
   Dearrow,
}

struct Dearrow;

#[sunbird_sdk::plugin(
   settings: Options,
   tags: Hook,
   grants: [rewrite, discord_write, http, surfaces],
   description: "Makes YouTube embed titles and thumbnails less sensationalist, powered by Dearrow",
   version: "0.5.0",
   author: "amaanq",
)]
impl Plugin for Dearrow {
   async fn init() -> Result<(), String> {
      move_old();
      let all = || {
         Filter {
            channel: None,
            guild:   None,
            author:  None,
         }
      };
      let create = sunbird::plugin::gateway::subscribe(
         Hook::Messages.into(),
         Event::MessageCreate.name(),
         all(),
      )?;
      let update = sunbird::plugin::gateway::subscribe(
         Hook::Messages.into(),
         Event::MessageUpdate.name(),
         all(),
      )?;
      let interceptor = intercept_responses(Hook::Messages.into(), &Route {
         method:   Some(Method::Get),
         endpoint: Api::Messages.into(),
      });
      HOOKS.set(Some((create, update, interceptor)));
      show_button(Options::load().hide_button);
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      if key == OptionsKey::HideButton {
         show_button(options.hide_button);
      }
   }

   fn action_visible(tag: Hook, message: &Message) -> bool {
      chosen(message.id()) == Some(tag == Hook::Restore)
   }

   async fn message_action(_tag: Hook, _child: Option<u32>, message: &Message) {
      toggle(message, None);
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      let [message, index, ..] = pin_ids(&payload)[..] else {
         return;
      };
      let Ok(index) = usize::try_from(index) else {
         return;
      };
      if let Some(message) = find_message(message).await {
         toggle(&message, Some(index));
      }
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let Some(message) = payload.message() else {
         return;
      };
      rebrand(&message).await;
   }

   async fn discord_rewrite_response(
      _tag: Hook,
      _request: DiscordRequest,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if status != 200 {
         return None;
      }
      let text = body.text()?;
      if !(text.contains("youtu.be") || text.contains("youtube")) {
         return None;
      }
      for message in body.messages() {
         apply(message.id(), &message.embeds()).await;
      }
      None
   }
}
