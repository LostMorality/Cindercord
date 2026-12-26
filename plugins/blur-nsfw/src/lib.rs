use std::{
   cell::{
      Cell as Slot,
      RefCell,
   },
   collections::{
      HashMap,
      HashSet,
      VecDeque,
   },
};

use exports::sunbird::plugin::rewrite_handler;
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
   },
   discord_write::intercept_responses,
   entities::{
      Attachment,
      AttachmentFlags,
      Body,
      Embed,
      Message,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::current_user,
   json::Value,
   log::{
      Level,
      write,
   },
   rewrite::intercept,
   stores::{
      Cell,
      drawn_message,
      sql,
   },
   surfaces::call,
   ui::{
      Decorator,
      Rendered,
      decorate,
   },
};
use sunbird_sdk::{
   Api,
   Decoration,
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Detail,
   Event,
   Surface,
};

/// How many messages with media are remembered.
const KEPT: usize = 5_000;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "blurAmount",
      title = "Blur Amount",
      description = "Blur Amount (in pixels)",
      default = 10.0
   )]
   blur_amount:         f64,
   #[setting(
      key = "blurAllChannels",
      title = "Blur All Channels",
      description = "Blur attachments in all channels (not just NSFW)",
      default = false
   )]
   blur_all_channels:   bool,
   #[setting(
      key = "ignoredChannels",
      title = "Ignored Channels",
      description = "List of channel IDs to not blur attachments in, separated by a space or comma",
      default = "",
      multiline
   )]
   ignored_channels:    String,
   #[setting(
      key = "blurImages",
      title = "Blur images",
      description = "Conceal images and image link previews in NSFW channels until revealed",
      default = true
   )]
   blur_images:         bool,
   #[setting(
      key = "blurVideos",
      title = "Blur videos",
      description = "Conceal videos and video link previews in NSFW channels until revealed",
      default = true
   )]
   blur_videos:         bool,
   #[setting(
      key = "blurGifs",
      title = "Blur GIFs",
      description = "Conceal GIF files and GIF embeds in NSFW channels until revealed",
      default = true
   )]
   blur_gifs:           bool,
   #[setting(
      key = "ignoreOwnMessages",
      title = "Ignore your own messages",
      description = "Do not conceal media sent by your own account",
      default = false
   )]
   ignore_own_messages: bool,
}

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   MessageCreate,
   MessageUpdate,
   Ready,
   GuildCreate,
   ChannelCreate,
   ChannelUpdate,
   Thread,
   ChannelMessagesGet,
   ChannelMessagesPost,
   ChannelPinsGet,
   Search,
   MessagePatch,
   Media,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::new());
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static RESPONSES: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
   /// Blurs pictures on the message, `None` where the client cannot and they
   /// become spoilers.
   static MEDIA: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static BLURS: Slot<bool> = const { Slot::new(false) };
}

/// The media of a message, for what the settings say of it.
#[derive(Clone, Copy)]
struct Seen {
   channel: u64,
   own:     bool,
   kinds:   Kinds,
}

/// Which kinds of media something holds.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Kinds {
   images: bool,
   videos: bool,
   gifs:   bool,
}

impl Kinds {
   const fn or(self, other: Self) -> Self {
      Self {
         images: self.images || other.images,
         videos: self.videos || other.videos,
         gifs:   self.gifs || other.gifs,
      }
   }

   const fn on(options: &Options) -> Self {
      Self {
         images: options.blur_images,
         videos: options.blur_videos,
         gifs:   options.blur_gifs,
      }
   }

   const fn meets(self, other: Self) -> bool {
      (self.images && other.images)
         || (self.videos && other.videos)
         || (self.gifs && other.gifs)
   }

   fn of_attachment(attachment: &Attachment) -> Self {
      let gifs = is_gif_attachment(attachment);
      Self {
         images: !gifs && is_kind(attachment, "image"),
         videos: !gifs && is_kind(attachment, "video"),
         gifs,
      }
   }

   fn of_embed(embed: &Embed) -> Self {
      let shows = |media: Option<sunbird::plugin::entities::Media>| {
         media.is_some_and(|media| !media_urls(&media).is_empty())
      };
      let gifs = is_gif_embed(embed);
      Self {
         images: !gifs && (shows(embed.image()) || shows(embed.thumbnail())),
         videos: !gifs
            && (embed.kind().is_some_and(|kind| kind == "video")
               || shows(embed.video())
               || ext_after_dot(&embed.url().unwrap_or_default(), &[
                  "mp4", "mov", "webm", "mkv", "m4v", "avi",
               ])),
         gifs,
      }
   }

   fn of_message(message: &Message) -> Self {
      let attachments = message.attachments();
      let embeds = message.embeds();
      let own = attachments
         .iter()
         .map(Self::of_attachment)
         .chain(embeds.iter().map(Self::of_embed));
      let forwarded = message.snapshots().into_iter().map(|it| Self::of_message(&it));
      own.chain(forwarded).fold(Self::default(), Self::or)
   }
}

struct State {
   nsfw:    HashSet<u64>,
   /// The category of a channel, or the channel of a thread.
   parents: HashMap<u64, u64>,
   self_id: Option<u64>,
   media:   HashMap<u64, Seen>,
   order:   VecDeque<u64>,
}

impl State {
   fn new() -> State {
      State {
         nsfw:    HashSet::new(),
         parents: HashMap::new(),
         self_id: None,
         media:   HashMap::new(),
         order:   VecDeque::new(),
      }
   }

   /// Remembers what media the message `id` holds, and forgets the oldest.
   fn remember(&mut self, id: u64, seen: Seen) {
      if self.media.insert(id, seen).is_none() {
         self.order.push_back(id);
      }
      while self.order.len() > KEPT {
         if let Some(old) = self.order.pop_front() {
            self.media.remove(&old);
         }
      }
   }

   fn record(&mut self, channel: &Value) {
      let Some(id) = channel.get("id").and_then(|id| id.unsigned()) else {
         return;
      };
      if channel.get("nsfw").and_then(|nsfw| nsfw.boolean()) == Some(true) {
         self.nsfw.insert(id);
      } else {
         self.nsfw.remove(&id);
      }
      match channel
         .get("parent_id")
         .and_then(|parent| parent.unsigned())
      {
         Some(parent) => self.parents.insert(id, parent),
         None => self.parents.remove(&id),
      };
   }

   /// Records the channels and threads `holder` lists.
   fn record_each(&mut self, holder: &Value) {
      for list in ["channels", "threads"] {
         for channel in holder
            .get(list)
            .map(|list| list.items())
            .unwrap_or_default()
         {
            self.record(&channel);
         }
      }
   }

   /// Whether media in `channel` is concealed. A thread is as age-restricted
   /// as its channel, and is left out with it, as a channel is with its
   /// category.
   fn blurs(&self, channel: u64, options: &Options) -> bool {
      let parent = self.parents.get(&channel);
      let nsfw = self.nsfw.contains(&channel) || parent.is_some_and(|id| self.nsfw.contains(id));
      (nsfw || options.blur_all_channels)
         && !options
            .ignored_channels
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter_map(|id| id.parse::<u64>().ok())
            .any(|id| id == channel || parent == Some(&id))
   }
}

fn ext_after_dot(url: &str, exts: &[&str]) -> bool {
   let lower = url.to_ascii_lowercase();
   let Some(dot) = lower.rfind('.') else {
      return false;
   };
   let rest = &lower[dot + 1..];
   for ext in exts {
      if rest == *ext {
         return true;
      }
      if let Some(after) = rest.strip_prefix(ext)
         && (after.is_empty() || after.starts_with('?') || after.starts_with('#'))
      {
         return true;
      }
   }
   false
}

fn media_urls(media: &sunbird::plugin::entities::Media) -> Vec<String> {
   let mut out = Vec::new();
   if let Some(url) = media.url()
      && !url.is_empty()
   {
      out.push(url);
   }
   if let Some(url) = media.proxy_url()
      && !url.is_empty()
   {
      out.push(url);
   }
   out
}

fn is_gif_urls(urls: &[String]) -> bool {
   urls.iter().any(|url| {
      let lower = url.to_ascii_lowercase();
      ext_after_dot(url, &["gif", "gifv"])
         || lower.contains("tenor.com/")
         || lower.contains("giphy.com/")
         || lower.contains("klipy.com/")
   })
}

fn attachment_urls(attachment: &Attachment) -> Vec<String> {
   let mut out = Vec::new();
   if let Some(url) = attachment.url()
      && !url.is_empty()
   {
      out.push(url);
   }
   if let Some(url) = attachment.proxy_url()
      && !url.is_empty()
   {
      out.push(url);
   }
   if let Some(filename) = attachment.filename()
      && !filename.is_empty()
   {
      out.push(filename);
   }
   out
}

fn is_gif_attachment(attachment: &Attachment) -> bool {
   if attachment
      .content_type()
      .is_some_and(|content_type| content_type.eq_ignore_ascii_case("image/gif"))
   {
      return true;
   }
   is_gif_urls(&attachment_urls(attachment))
}

fn is_gif_embed(embed: &Embed) -> bool {
   if embed
      .kind()
      .is_some_and(|kind| kind.eq_ignore_ascii_case("gif") || kind.eq_ignore_ascii_case("gifv"))
   {
      return true;
   }
   let mut urls = Vec::new();
   if let Some(url) = embed.url()
      && !url.is_empty()
   {
      urls.push(url);
   }
   for media in [embed.image(), embed.video(), embed.thumbnail()]
      .into_iter()
      .flatten()
   {
      urls.extend(media_urls(&media));
   }
   is_gif_urls(&urls)
}

fn is_kind(attachment: &Attachment, kind: &str) -> bool {
   attachment.content_type().is_some_and(|content_type| {
      content_type
         .to_ascii_lowercase()
         .starts_with(&format!("{kind}/"))
   })
}

fn spoiler_attachment(attachment: &Attachment) -> bool {
   let flags = attachment.flags();
   if flags.contains(AttachmentFlags::IS_SPOILER) {
      return false;
   }
   attachment.set_flags(flags | AttachmentFlags::IS_SPOILER).is_ok()
}

fn spoiler_link(message: &Message, url: &str) -> bool {
   let Some(content) = message.content() else {
      return false;
   };
   if url.is_empty() || !content.contains(url) || content.contains(&format!("|| {url} ||")) {
      return false;
   }
   let new = content
      .split(url)
      .collect::<Vec<_>>()
      .join(&format!("|| {url} ||"));
   message.set_content(&new).is_ok()
}

fn conceal(message: &Message) -> bool {
   if Options::load().ignore_own_messages {
      let self_id = STATE.with_borrow(|state| state.self_id);
      if let Some(self_id) = self_id
         && let Some(author) = message.author()
         && author.id() == Some(self_id)
      {
         return false;
      }
   }
   let mut changed = false;
   let options = Options::load();
   let on = Kinds::on(&options);
   for attachment in message.attachments() {
      if Kinds::of_attachment(&attachment).meets(on) && spoiler_attachment(&attachment) {
         changed = true;
      }
   }
   let embed_links = message
      .embeds()
      .iter()
      .filter(|embed| Kinds::of_embed(embed).meets(on))
      .map(|embed| embed.url().unwrap_or_default())
      .collect::<Vec<_>>();
   for embed_url in embed_links {
      if spoiler_link(message, &embed_url) {
         changed = true;
      }
   }
   for snapshot in message.snapshots() {
      if conceal(&snapshot) {
         changed = true;
      }
   }
   changed
}

/// Remembers the media of `message`, for when the client draws it. An `edit`
/// that says nothing of its files or links leaves them as they were, and one
/// that brings the first of them has the message drawn again. One that leaves
/// out either adds to what is known.
fn note(message: &Message, channel: u64, edit: bool) {
   let Some(id) = message.id() else {
      return;
   };
   let kinds = Kinds::of_message(message);
   let partial = edit && {
      let json = message.json();
      ["attachments", "embeds"]
         .iter()
         .any(|key| json.get(key).is_none())
   };
   let author = message.author().and_then(|author| author.id());
   let changed = STATE.with_borrow_mut(|state| {
      let known = state.media.get(&id).copied();
      if kinds == Kinds::default() {
         return false;
      }
      let kinds = known
         .filter(|_| partial)
         .map_or(kinds, |known| known.kinds.or(kinds));
      let own = match author {
         Some(author) => state.self_id == Some(author),
         None => known.is_some_and(|known| known.own),
      };
      let changed = known.map_or(edit, |known| known.kinds != kinds);
      state.remember(id, Seen { channel, own, kinds });
      changed
   });
   if changed {
      redraw(Some(id));
   }
}

fn redraw(id: Option<u64>) {
   MEDIA.with_borrow(|media| {
      if let Some(media) = media {
         media.invalidate(id);
      }
   });
}

/// Whether the client blurs pictures, when this starts to.
fn start_blur() -> bool {
   let parts = call(
      Surface::Decorations.name(),
      DecorationsOp::Supports.name(),
      "null",
   )
   .map(DecorationParts::new)
   .unwrap_or_default();
   if !parts.has(DecorationPart::MediaBlur) {
      return false;
   }
   match decorate(Hook::Media.into(), Decoration::MessageMedia.name(), 0) {
      Ok(media) => {
         MEDIA.set(Some(media));
         true
      },
      Err(err) => {
         write(Level::Warn, &format!("media turns into spoilers: {}", err.name()));
         false
      },
   }
}

/// Remembers a message drawn before this heard of it: from the client's own
/// cache, or from before this started.
fn look_up(id: u64) {
   if STATE.with_borrow(|state| state.media.contains_key(&id)) {
      return;
   }
   if let Some(message) = drawn_message(id)
      && let Some(channel) = message.channel()
   {
      note(&message, channel, false);
   }
}

fn apply(message: &Message, edit: bool) -> bool {
   let Some(channel) = message.channel() else {
      return false;
   };
   if BLURS.get() {
      note(message, channel, edit);
      return false;
   }
   if !STATE.with_borrow(|state| state.blurs(channel, &Options::load())) {
      return false;
   }
   let replied = message
      .referenced()
      .is_some_and(|referenced| conceal(&referenced));
   conceal(message) || replied
}

/// The channel a cache key or a `parent_id` names. Keys are `guild:channel`,
/// each id zero-padded to 20 digits.
fn cell_id(cell: Option<&Cell>) -> Option<u64> {
   let text = match cell? {
      Cell::Text(text) => text.clone(),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok()?,
      Cell::Integer(id) => return u64::try_from(*id).ok(),
      _ => return None,
   };
   text.rsplit(':').next()?.parse().ok()
}

struct BlurNsfw;

#[sunbird_sdk::plugin(
      grants: [rewrite, discord_write, surfaces],
   description: "Blur attachments in NSFW channels until hovered",
   version: "0.5.0",
   author: "toxin.zero",
   tags: Hook,
   settings: Options,
)]
impl Plugin for BlurNsfw {
   async fn init() -> Result<(), String> {
      STATE.with_borrow_mut(|state| {
         state.self_id = current_user();
      });
      BLURS.set(start_blur());

      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = vec![
         intercept(Hook::MessageCreate.into(), Event::MessageCreate.name(), all)?,
         intercept(Hook::MessageUpdate.into(), Event::MessageUpdate.name(), all)?,
         subscribe(Hook::GuildCreate.into(), Event::GuildCreate.name(), all)?,
         subscribe(Hook::ChannelCreate.into(), Event::ChannelCreate.name(), all)?,
         subscribe(Hook::ChannelUpdate.into(), Event::ChannelUpdate.name(), all)?,
      ];
      // Mobile Phoenix never passes READY through the gateway, and the
      // channel cache read below covers it there.
      hooks.extend(subscribe(Hook::Ready.into(), Event::Ready.name(), all).ok());
      for event in ["THREAD_CREATE", "THREAD_UPDATE", "THREAD_LIST_SYNC"] {
         hooks.extend(subscribe(Hook::Thread.into(), event, all).ok());
      }
      HOOKS.set(hooks);

      let responses = vec![
         intercept_responses(Hook::ChannelMessagesGet.into(), &Route {
            method:   Some(Method::Get),
            endpoint: Api::Messages.into(),
         }),
         intercept_responses(Hook::ChannelMessagesPost.into(), &Route {
            method:   Some(Method::Post),
            endpoint: Api::Messages.into(),
         }),
         intercept_responses(Hook::ChannelPinsGet.into(), &Route {
            method:   Some(Method::Get),
            endpoint: Api::Pins.into(),
         }),
         intercept_responses(Hook::Search.into(), &Route {
            method:   None,
            endpoint: Api::Search.into(),
         }),
         intercept_responses(Hook::MessagePatch.into(), &Route {
            method:   Some(Method::Patch),
            endpoint: Api::Message.into(),
         }),
      ];

      RESPONSES.set(responses);

      // The channel cache is read once at startup; the hooks read the set
      // synchronously.
      match sql(
         "SELECT k, CAST(parent AS TEXT), nsfw FROM (SELECT k, json_extract(CAST(v AS TEXT), \
          '$.parent_id') AS parent, coalesce(json_extract(CAST(v AS TEXT), '$.nsfw'), 0) AS nsfw \
          FROM channels) WHERE nsfw = 1 OR parent IS NOT NULL"
            .to_owned(),
         Vec::new(),
      )
      .await
      {
         Ok(rows) => {
            STATE.with_borrow_mut(|state| {
               for row in &rows.rows {
                  let Some(id) = cell_id(row.first()) else {
                     continue;
                  };
                  if matches!(row.get(2), Some(Cell::Integer(1))) {
                     state.nsfw.insert(id);
                  }
                  if let Some(parent) = cell_id(row.get(1)) {
                     state.parents.insert(id, parent);
                  }
               }
            });
         },
         Err(err) => write(Level::Warn, &format!("reading the channel cache: {err}")),
      }
      // What was drawn before the channels were known.
      redraw(None);
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      redraw(None);
   }

   async fn account_switched(user: u64) {
      STATE.with_borrow_mut(|state| state.self_id = Some(user));
      redraw(None);
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      look_up(id);
      let options = Options::load();
      let shown = STATE.with_borrow(|state| {
         state.media.get(&id).is_some_and(|seen| {
            state.blurs(seen.channel, &options)
               && seen.kinds.meets(Kinds::on(&options))
               && !(seen.own && options.ignore_own_messages)
         })
      });
      // Pixels are whole from 0 to 100.
      #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped")]
      let blur = options.blur_amount.clamp(0.0, 100.0).round() as u16;
      if !shown || blur == 0 {
         return None;
      }
      let detail = Detail {
         blur: Some(blur),
         ..Detail::default()
      };
      call(
         Surface::Decorations.name(),
         DecorationsOp::Detail.name(),
         &detail.json(),
      )
      .ok()?;
      Some(Rendered {
         pieces: Vec::new(),
         tint:   None,
      })
   }

   fn rewrite(tag: Hook, payload: &Payload) -> rewrite_handler::Verdict {
      let Some(message) = payload.message() else {
         return rewrite_handler::Verdict::Keep;
      };
      apply(&message, matches!(tag, Hook::MessageUpdate));
      rewrite_handler::Verdict::Keep
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let json = payload.json();
      let changed = STATE.with_borrow_mut(|state| {
         let before = state.nsfw.clone();
         match tag {
            Hook::Ready => {
               for guild in json
                  .get("guilds")
                  .map(|list| list.items())
                  .unwrap_or_default()
               {
                  state.record_each(&guild);
               }
            },
            Hook::GuildCreate => state.record_each(&json),
            Hook::ChannelCreate | Hook::ChannelUpdate => state.record(&json),
            // A THREAD_LIST_SYNC lists threads, the others are one.
            Hook::Thread if json.get("threads").is_some() => state.record_each(&json),
            Hook::Thread => state.record(&json),
            _ => {},
         }
         before != state.nsfw
      });
      if changed {
         redraw(None);
      }
   }

   async fn discord_rewrite_response(
      _tag: Hook,
      _request: Request,
      status: u16,
      body: &Body,
   ) -> Option<sunbird::plugin::discord::Response> {
      if !(200..300).contains(&status) {
         return None;
      }
      for message in body.messages() {
         apply(&message, false);
      }
      None
   }
}
