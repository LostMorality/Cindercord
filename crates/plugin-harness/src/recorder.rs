//! A platform that draws nothing, writes down every call, and refuses the
//! ones the client it stands in for lacks.

use std::{
   collections::{
      BTreeMap,
      BTreeSet,
      VecDeque,
   },
   ffi::c_void,
   fmt::{
      self,
      Display,
      Formatter,
   },
   path::{
      Path,
      PathBuf,
   },
   str::FromStr,
   sync::{
      Arc,
      Mutex,
      MutexGuard,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use base64::{
   Engine as _,
   prelude::BASE64_STANDARD,
};
use phoenix_hook::image::Image;
use phoenix_runtime::{
   Banner,
   BoxPlace,
   ButtonSpec,
   ChoiceSpec,
   CommandRefusal,
   Decoration,
   DmListLayoutSpec,
   EmojiPicture,
   Face,
   FloatingPanelLook,
   Gesture,
   HeldKeys,
   Here,
   Holding,
   IconSpec,
   ImageLens,
   Look,
   LookError,
   MenuSide,
   MenuTarget,
   MountSlot,
   Notice,
   PageControl,
   PageSpec,
   PanelSpec,
   Picker,
   Platform,
   SecretError,
   Share,
   ShareSources,
   ShortcutSpec,
   ShortcutWait,
   SoundFile,
   SoundSource,
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
   ThemeInfo,
   Tweak,
   UiRefusal,
   VoiceAction,
   WasmAction,
   WasmCommand,
   WasmCompletions,
   WasmDecorator,
   WasmGifAction,
   WasmMediaAction,
   WasmTab,
   account::FrontAccount,
   capabilities::{
      self,
      MobileSlot,
      MobileTweak,
   },
   discord::{
      Authorization,
      DiscordError,
   },
   fetch::{
      FetchError,
      Request,
      Response,
   },
   permissions::Permissions,
   store::{
      Rows,
      StoreError,
   },
};
use rquickjs::{
   Ctx,
   Object,
};

use crate::{
   RawRequest,
   app::{
      self,
      Api,
   },
   discord::Discord,
};

/// The signed-in user every run sees.
pub const ACCOUNT: u64 = 1;

/// The flag on a message only this device sees.
const EPHEMERAL: u64 = 1 << 6;

type Delivery = Box<dyn FnOnce() + Send>;

/// Where a menu row was put: on `side` of Discord's own `row`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
   pub side: MenuSide,
   pub row:  String,
}

/// What a command answered, if `message` is one only this device sees.
pub fn answer(message: &str) -> Option<String> {
   #[derive(serde::Deserialize)]
   struct Answer {
      content: String,
      flags:   u64,
   }

   serde_json::from_str::<Answer>(message)
      .ok()
      .filter(|answer| answer.flags & EPHEMERAL != 0)
      .map(|answer| answer.content)
}

#[expect(clippy::struct_excessive_bools, reason = "each is its own switch")]
struct State {
   query:    Option<[Delivery; 2]>,
   answer:   Option<Delivery>,
   fetch:    Option<Delivery>,
   drawn:    Option<(u64, Arc<str>)>,
   trace:    Vec<String>,
   /// How many holds were handed out.
   holds:    u64,
   /// What the plugins registered and have not taken back.
   kept:     BTreeSet<String>,
   host:     Host,
   /// Menu rows by the menu they sit in, with their labels and registered children.
   actions:  Vec<(MenuTarget, String, Vec<String>, u64)>,
   /// The menu rows put beside one of Discord's own, by id.
   placed:   BTreeMap<u64, Placement>,
   /// Buttons on message media, with their labels.
   media:    Vec<(String, u64)>,
   /// The status each scripted Discord request gets, and the body when the
   /// test gave one.
   replies:  Vec<ScriptedReply>,
   requests: Vec<Api>,
   toasts:   Vec<String>,
   /// The links the plugins opened in the browser.
   opened:   Vec<String>,
   /// The channels the plugins opened the voice message recorder in.
   voice:    Vec<u64>,
   copied:   Vec<String>,
   /// Text the plugins typed into the message box, oldest first.
   composed: Vec<String>,
   /// Unsent drafts survive closing their message boxes.
   drafts:   BTreeMap<u64, String>,
   /// The banners the plugins showed.
   banners:  Vec<app::Banner>,
   /// The themes and fonts the plugins have on.
   looks:    Vec<(u64, Look)>,
   sounds:   Vec<ReplacedSound>,
   library:  Vec<SoundFile>,
   imported: Vec<String>,
   file:     Option<Result<bool, UiRefusal>>,
   /// The file the next picker answers with.
   path:     Option<PathBuf>,
   /// The tweaks the plugins hold.
   tweaks:   Vec<(u64, Tweak)>,
   /// A tweak this client's build turned out to lack.
   lacks:    Option<Tweak>,
   /// The parts of Discord the plugins keep hidden, by the host's id.
   hidden:   Vec<(u64, String)>,
   /// What sites other than Discord answer, by the start of the URL.
   web:          Vec<(String, Response)>,
   voice_status: BTreeMap<u64, String>,
   front:    u64,
   switch:   Option<u64>,
   /// What comes during the next read of a cache table.
   reading:  Option<(String, Delivery)>,
   /// The cache tables that can't be read.
   unread:   Vec<String>,
   /// How many more status changes Discord refuses.
   refusals: usize,
   parallel: bool,
   /// The URLs the plugins asked of them, oldest first.
   fetched:  Vec<String>,
   /// Every request the plugins made, there and to Discord, oldest first.
   raw:      Vec<RawRequest>,
   /// The panel drawn above the account's own, when one is.
   panel:    Option<PanelSpec>,
   /// The custom Home DM list layout when a plugin holds it.
   dm_list:  Option<(u64, DmListLayoutSpec)>,
   lens:     Option<(u64, ImageLens)>,
   /// The page the plugins last opened, as last drawn.
   page:     Option<(u64, PageSpec)>,
   /// The options the user takes in the pickers still to come.
   picks:    VecDeque<u32>,
   /// Mounted buttons by slot, as last drawn.
   buttons:  Vec<(MountSlot, ButtonSpec, u64)>,
   /// The shortcuts the plugins hold while Discord is focused, oldest first.
   shortcuts: Vec<(u64, ShortcutSpec)>,
   /// Mounted pictures by handle, server folder and URL.
   icons:    Vec<(u64, u64, String)>,
   /// The keys the user holds down.
   held:     HeldKeys,
   /// The global shortcuts the plugins hold, oldest first.
   global:   Vec<(u64, ShortcutSpec)>,
   /// The keys the user presses at the recordings still to come.
   pressing: VecDeque<ShortcutSpec>,
   /// What the plugins listen to on the surfaces, oldest first.
   surfaces: Vec<SurfaceListener>,
   /// The surfaces this client lacks beyond what its system does. Sounds play
   /// one at a time until a scenario offers the audio one, toasts are plain
   /// until it offers the notices one, and settings pages take no nodes or
   /// looks until it offers theirs.
   lacking:  Vec<Surface>,
   /// What the composer surface was asked, oldest first, and the files its
   /// `uploads` answers.
   composer: Vec<(String, serde_json::Value)>,
   /// The text beside the icon of the plugin's button in the message box.
   beside: Option<String>,
   /// How often a plugin kept the flash off the next jump.
   quiet_jumps: usize,
   /// The text selected in the open chat.
   selected: Option<String>,
   /// The messages a plugin opened the thread window for.
   threaded: Vec<u64>,
   /// Every surface operation the host has, as the plugin called it.
   surface_calls: Vec<(Surface, String, serde_json::Value)>,
   /// How many plays of Discord's sounds a plugin left out.
   skipped:  usize,
   /// Those of them a plugin still waits for.
   skipping: usize,
   /// Who a plugin shows in the reactions, by message and reaction.
   reactors: BTreeMap<(String, String), Vec<String>>,
   uploads:  String,
   /// What its `get-draft` answers.
   in_box:   serde_json::Value,
   /// The members asked for on the gateway connection, oldest first, by the
   /// nonce their answer carries.
   members:  Vec<(String, serde_json::Value)>,
   /// What the plugins drew in a profile's popouts, oldest first.
   popouts:  Vec<serde_json::Value>,
   /// How often a plugin had Discord leave idle.
   idle_exits: usize,
   reconnects: usize,
   /// The files on this computer behind a message's attachments, by name.
   attached: Vec<(String, Vec<u8>)>,
   /// How often a plugin had the voice state sent again.
   voice_resends: usize,
   /// The pictures the plugins had the client keep, by the names it gave.
   pictures: Vec<(String, serde_json::Value)>,
   /// Whether the client's voice panel takes no text.
   bare_voice: bool,
   /// The client's user panel takes no nodes.
   plain_panels: bool,
   /// Where the text of each message shows, as `message-bounds` answers it.
   bounds:   BTreeMap<u64, serde_json::Value>,
   /// Discord's own theme, once known.
   theme:    Option<String>,
   /// What the plugin shares with others, by key.
   shared:   BTreeMap<String, serde_json::Value>,
   /// What other plugins share and whether they are on, by plugin and key.
   offered:  BTreeMap<(String, String), (bool, serde_json::Value)>,
   /// The rows the plugin adds to the toolbox.
   toolbox:  serde_json::Value,
   /// The themes the plugin store lists.
   themes:   serde_json::Value,
   /// The games Discord's detection found before.
   seen_games: serde_json::Value,
   /// What the audio surface plays: the sound's id, its plugin, and what it
   /// was started with.
   playing:  Vec<(u64, String, serde_json::Value)>,
   /// What the notices surface was asked to show: its id, its op and what
   /// for, oldest first.
   notices:  Vec<(u64, String, serde_json::Value)>,
   /// The looks plugins gave the fields of their settings pages, by plugin.
   fields:   BTreeMap<String, serde_json::Value>,
   /// The buttons beside the close button of the settings, each with its
   /// plugin and as it was asked for.
   header:   Vec<(String, serde_json::Value)>,
   /// The node trees on that page, with the notice each stands in for.
   cards:    Vec<(u64, Option<String>, PageSpec)>,
   /// The node trees in Discord's own boxes.
   boxed:    Vec<(u64, BoxPlace, PageSpec)>,
   /// The files added to a chat's upload prompt: its channel, whether they
   /// count as pasted, and where they are.
   staged:   Vec<(u64, bool, Vec<PathBuf>)>,
   /// The chat's upload tray is not found in this build.
   no_tray:  bool,
   /// Nodes can't go in Discord's own boxes in this build.
   no_boxes: bool,
   plain_dm_list: bool,
   /// The emojis drawn from the system's font.
   emojis:   Vec<String>,
   /// The rows of the menu a plugin opened over a box of Discord's.
   pin_menu: serde_json::Value,
   /// The plugin's own settings page is on screen, which a recording needs.
   settings: bool,
   /// Who listens for the running games.
   games:    Vec<u64>,
   /// The system's secret store, by owner and name.
   secrets:  BTreeMap<(String, String), String>,
   discord:  Discord,
}

impl State {
   const fn next(&mut self) -> u64 {
      self.holds += 1;
      self.holds
   }
}

/// A sound a plugin replaced, and the hold that gives it back.
struct ReplacedSound {
   held:   u64,
   name:   String,
   source: SoundSource,
   volume: u8,
}

/// A scripted answer to a request to Discord.
struct ScriptedReply {
   request: Api,
   status:  u16,
   /// The body; `None` takes the one a 200 would hold.
   body:    Option<Vec<u8>>,
}

/// The client the plugins believe they run in.
#[derive(Clone, Copy, Debug)]
pub enum Host {
   Android,
   Ios,
   Linux,
   Macos,
   Windows,
}

impl Host {
   pub const ALL: [Self; 5] = [
      Self::Android,
      Self::Ios,
      Self::Linux,
      Self::Macos,
      Self::Windows,
   ];

   /// Whether this client can show two composers side by side.
   #[must_use]
   pub const fn desktop(self) -> bool {
      match self {
         Self::Linux | Self::Macos | Self::Windows => true,
         Self::Android | Self::Ios => false,
      }
   }

   fn desktop_ui(self) -> Result<(), UiRefusal> {
      self
         .desktop()
         .then_some(())
         .ok_or(UiRefusal::NotOnThisPlatform)
   }

   fn windows_share(self) -> Result<(), DiscordError> {
      matches!(self, Self::Windows)
         .then_some(())
         .ok_or(DiscordError::NotOnThisPlatform)
   }

   fn windows_ui(self) -> Result<(), UiRefusal> {
      matches!(self, Self::Windows)
         .then_some(())
         .ok_or(UiRefusal::NotOnThisPlatform)
   }

   fn desktop_look(self) -> Result<(), LookError> {
      self
         .desktop()
         .then_some(())
         .ok_or(LookError::NotOnThisPlatform)
   }

   fn android_fonts(self) -> Result<(), LookError> {
      matches!(self, Self::Android)
         .then_some(())
         .ok_or(LookError::NotOnThisPlatform)
   }

   /// The OS and CPU as `std::env::consts` names them.
   #[must_use]
   pub const fn names(self) -> (&'static str, &'static str) {
      match self {
         Self::Android => ("android", "aarch64"),
         Self::Ios => ("ios", "aarch64"),
         Self::Linux => ("linux", "x86_64"),
         Self::Macos => ("macos", "aarch64"),
         Self::Windows => ("windows", "x86_64"),
      }
   }
}

impl FromStr for Host {
   type Err = ();

   fn from_str(name: &str) -> Result<Self, ()> {
      Self::ALL
         .into_iter()
         .find(|host| host.names().0 == name)
         .ok_or(())
   }
}

impl Display for Host {
   fn fmt(&self, out: &mut Formatter<'_>) -> fmt::Result {
      out.write_str(self.names().0)
   }
}

/// The font families installed where the plugins run.
pub const FONTS: [&str; 3] = ["Inter", "Inter Display", "JetBrains Mono"];

pub struct Recorder(Mutex<Option<State>>);

pub static RECORDER: Recorder = Recorder(Mutex::new(None));

/// Held by Discord's network thread while it hands the client a response.
static NETWORK: Mutex<()> = Mutex::new(());

/// Runs `hand_over` as Discord's network thread hands the client a response,
/// so nothing a plugin sends leaves before it returns.
pub fn on_network<R>(hand_over: impl FnOnce() -> R) -> R {
   let _network = NETWORK.lock().unwrap_or_else(PoisonError::into_inner);
   hand_over()
}

pub fn record(line: String) {
   RECORDER.with(|state| state.trace.push(line));
}

impl Recorder {
   #[expect(clippy::too_many_lines, reason = "one line per thing recorded")]
   fn with<R>(&self, run: impl FnOnce(&mut State) -> R) -> R {
      let mut state: MutexGuard<'_, Option<State>> =
         self.0.lock().unwrap_or_else(PoisonError::into_inner);
      run(state.get_or_insert_with(|| {
         State {
            query:    None,
            answer:   None,
            fetch:    None,
            drawn:    None,
            trace:    Vec::new(),
            holds:    0,
            kept:     BTreeSet::new(),
            host:     Host::Linux,
            actions:  Vec::new(),
            placed:   BTreeMap::new(),
            media:    Vec::new(),
            replies:  Vec::new(),
            requests: Vec::new(),
            toasts:   Vec::new(),
            opened:   Vec::new(),
            voice:    Vec::new(),
            copied:   Vec::new(),
            composed: Vec::new(),
            drafts:   BTreeMap::new(),
            banners:  Vec::new(),
            looks:    Vec::new(),
            sounds:   Vec::new(),
            library:  Vec::new(),
            imported: Vec::new(),
            file:     None,
            path:     None,
            tweaks:   Vec::new(),
            lacks:    None,
            hidden:   Vec::new(),
            web:          Vec::new(),
            voice_status: BTreeMap::new(),
            front:    ACCOUNT,
            switch:   None,
            reading:  None,
            unread:   Vec::new(),
            refusals: 0,
            parallel: false,
            fetched:  Vec::new(),
            raw:      Vec::new(),
            panel:    None,
            dm_list:  None,
            lens:     None,
            page:     None,
            picks:    VecDeque::new(),
            buttons:  Vec::new(),
            shortcuts: Vec::new(),
            icons:    Vec::new(),
            held:     HeldKeys::default(),
            global:   Vec::new(),
            pressing: VecDeque::new(),
            surfaces: Vec::new(),
            lacking:  vec![
               Surface::Audio,
               Surface::Composer,
               Surface::Menus,
               Surface::Notices,
               Surface::Presence,
               Surface::SettingsPages,
            ],
            composer: Vec::new(),
            beside: None,
            quiet_jumps: 0,
            selected: None,
            threaded: Vec::new(),
            surface_calls: Vec::new(),
            skipped:  0,
            skipping: 0,
            reactors: BTreeMap::new(),
            uploads:  "[]".to_owned(),
            in_box:   serde_json::Value::Null,
            members:  Vec::new(),
            popouts:  Vec::new(),
            idle_exits: 0,
            reconnects: 0,
            attached: Vec::new(),
            voice_resends: 0,
            pictures: Vec::new(),
            bare_voice: false,
            plain_panels: false,
            bounds:   BTreeMap::new(),
            theme:    None,
            shared:   BTreeMap::new(),
            offered:  BTreeMap::new(),
            toolbox:  serde_json::json!([]),
            themes:   serde_json::json!([]),
            seen_games: serde_json::json!([]),
            playing:  Vec::new(),
            notices:  Vec::new(),
            fields:   BTreeMap::new(),
            header:   Vec::new(),
            cards:    Vec::new(),
            boxed:    Vec::new(),
            staged:   Vec::new(),
            no_tray:  false,
            no_boxes: false,
            plain_dm_list: false,
            emojis:   Vec::new(),
            pin_menu: serde_json::Value::Null,
            settings: false,
            games:    Vec::new(),
            secrets:  BTreeMap::new(),
            discord:  Discord::default(),
         }
      }))
   }

   /// Answers as `host`'s client from here on, refusing the calls it lacks.
   pub fn run_as(&self, host: Host) {
      self.with(|state| state.host = host);
   }

   pub fn lack(&self, tweak: Tweak) {
      self.with(|state| state.lacks = Some(tweak));
   }

   pub fn on_query(&self, deliveries: [Delivery; 2]) {
      self.with(|state| state.query = Some(deliveries));
   }

   pub fn before_answer(&self, deliver: Delivery) {
      self.with(|state| state.answer = Some(deliver));
   }

   pub fn on_fetch(&self, deliver: Delivery) {
      self.with(|state| state.fetch = Some(deliver));
   }

   pub fn draw(&self, id: u64, message: String) {
      self.with(|state| state.drawn = Some((id, message.into())));
   }

   pub fn reply(&self, request: Api, status: u16) {
      self.reply_with(request, status, None);
   }

   pub fn reply_with(&self, request: Api, status: u16, body: Option<Vec<u8>>) {
      self.with(|state| {
         state.replies.push(ScriptedReply {
            request,
            status,
            body,
         });
      });
   }

   /// The id and label of the row the plugins last added to `menu`.
   pub fn action(&self, menu: MenuTarget) -> Option<(u64, String)> {
      self.with(|state| {
         state
            .actions
            .iter()
            .rev()
            .find(|(known, ..)| *known == menu)
            .map(|(_, label, _, id)| (*id, label.clone()))
      })
   }

   /// The id and label of every row the plugins added to `menu`, oldest first.
   pub fn actions(&self, menu: MenuTarget) -> Vec<(u64, String)> {
      self.with(|state| {
         state
            .actions
            .iter()
            .filter(|(known, ..)| *known == menu)
            .map(|(_, label, _, id)| (*id, label.clone()))
            .collect()
      })
   }

   /// Where action `id` was put.
   pub fn action_place(&self, id: u64) -> Option<Placement> {
      self.with(|state| state.placed.get(&id).cloned())
   }

   /// The submenu labels registered on action `id`.
   pub fn action_children(&self, id: u64) -> Vec<String> {
      self.with(|state| {
         state
            .actions
            .iter()
            .find(|(.., known)| *known == id)
            .map_or_default(|(_, _, children, _)| children.clone())
      })
   }

   /// The ids of the media buttons labeled `label`, oldest first.
   pub fn media_buttons(&self, label: &str) -> Vec<u64> {
      self.with(|state| {
         state
            .media
            .iter()
            .filter(|(known, _)| known == label)
            .map(|(_, id)| *id)
            .collect()
      })
   }

   /// The id and spec of the button the plugins last mounted in `slot`.
   pub fn button(&self, slot: MountSlot) -> Option<(u64, ButtonSpec)> {
      self.with(|state| {
         state
            .buttons
            .iter()
            .rev()
            .find(|(known, ..)| *known == slot)
            .map(|(_, button, id)| (*id, button.clone()))
      })
   }

   /// Every button in `slot`, in the order they were mounted.
   pub fn buttons(&self, slot: MountSlot) -> Vec<(u64, ButtonSpec)> {
      self.with(|state| {
         state
            .buttons
            .iter()
            .filter(|(known, _, id)| {
               *known == slot && state.kept.contains(&format!("button {id}"))
            })
            .map(|(_, button, id)| (*id, button.clone()))
            .collect()
      })
   }

   pub fn voice_resends(&self) -> usize {
      self.with(|state| state.voice_resends)
   }

   /// Runs `run` on the Discord the plugins talk to.
   pub fn discord<R>(&self, run: impl FnOnce(&mut Discord) -> R) -> R {
      self.with(|state| run(&mut state.discord))
   }

   pub fn games(&self) -> Vec<u64> {
      self.with(|state| state.games.clone())
   }

   pub fn requests(&self) -> Vec<Api> {
      self.with(|state| state.requests.clone())
   }

   pub fn page(&self) -> Option<(u64, PageSpec)> {
      self.with(|state| state.page.clone())
   }

   /// Takes page `id` off the screen, as Discord does when it is dismissed.
   pub fn dismiss_page(&self, id: u64) {
      self.free(&format!("page {id}"));
      self.with(|state| state.page.take_if(|(open, _)| *open == id));
   }

   pub fn voice_status(&self) -> Option<String> {
      self.with(|state| state.voice_status.values().next().cloned())
   }

   pub fn panel(&self) -> Option<PanelSpec> {
      self.with(|state| state.panel.clone())
   }

   pub fn lens(&self) -> Option<(u64, ImageLens)> {
      self.with(|state| state.lens)
   }

   pub fn dm_list(&self) -> Option<DmListLayoutSpec> {
      self.with(|state| state.dm_list.as_ref().map(|(_, layout)| layout.clone()))
   }

   pub fn web(&self, url: &str, status: u16, body: Vec<u8>, location: Option<&str>) {
      let reply = Response {
         status: i32::from(status),
         headers: location
            .into_iter()
            .map(|next| ("Location".to_owned(), next.to_owned()))
            .collect(),
         body,
      };
      self.with(|state| state.web.push((url.to_owned(), reply)));
   }

   pub fn switch_on_fetch(&self, user: u64) {
      self.with(|state| state.switch = Some(user));
   }

   pub fn on_read(&self, table: &str, deliver: Delivery) {
      self.with(|state| state.reading = Some((format!("FROM {table} "), deliver)));
   }

   pub fn unread(&self, tables: &[&str]) {
      self.with(|state| {
         state.unread = tables.iter().map(|table| format!("FROM {table} ")).collect();
      });
   }

   pub fn refuse_status(&self, times: usize) {
      self.with(|state| state.refusals = times);
   }

   pub fn accounts(&self, front: u64, parallel: bool) {
      self.with(|state| {
         state.front = front;
         state.parallel = parallel;
      });
   }

   pub fn fetched(&self) -> Vec<String> {
      self.with(|state| state.fetched.clone())
   }

   pub fn raw_requests(&self) -> Vec<RawRequest> {
      self.with(|state| state.raw.clone())
   }

   pub fn pick_sound(&self, result: Result<bool, UiRefusal>) {
      self.with(|state| state.file = Some(result));
   }

   pub fn pick_path(&self, path: PathBuf) {
      self.with(|state| state.path = Some(path));
   }

   pub fn sound(&self, name: &str) -> Option<SoundSource> {
      self.with(|state| {
         state
            .sounds
            .iter()
            .rev()
            .find(|sound| sound.name == name)
            .map(|sound| sound.source.clone())
      })
   }

   pub fn sound_volume(&self, name: &str) -> Option<u8> {
      self.with(|state| {
         state
            .sounds
            .iter()
            .rev()
            .find(|sound| sound.name == name)
            .map(|sound| sound.volume)
      })
   }

   /// The listeners for `kind` on `area`, oldest first.
   pub fn listeners(&self, area: Surface, kind: &str) -> Vec<SurfaceListener> {
      self.with(|state| {
         state
            .surfaces
            .iter()
            .filter(|listener| listener.area == area && listener.kind == kind)
            .cloned()
            .collect()
      })
   }

   pub fn offer(&self, area: Surface) {
      self.with(|state| state.lacking.retain(|&lacking| lacking != area));
   }

   pub fn member_requests(&self) -> Vec<(String, serde_json::Value)> {
      self.with(|state| std::mem::take(&mut state.members))
   }

   pub fn popouts(&self) -> Vec<serde_json::Value> {
      self.with(|state| std::mem::take(&mut state.popouts))
   }

   pub fn bare_voice(&self) {
      self.with(|state| state.bare_voice = true);
   }

   pub fn plain_panels(&self) {
      self.with(|state| state.plain_panels = true);
   }

   pub fn pictures(&self) -> Vec<(String, serde_json::Value)> {
      self.with(|state| state.pictures.clone())
   }

   /// Has the files a message carries be `files`.
   pub fn attach(&self, files: Vec<(String, Vec<u8>)>) {
      self.with(|state| state.attached = files);
   }

   /// How often plugins had the gateway sign in as a new session since this
   /// was last asked.
   pub fn reconnects(&self) -> usize {
      self.with(|state| std::mem::take(&mut state.reconnects))
   }

   pub fn idle_exits(&self) -> usize {
      self.with(|state| std::mem::take(&mut state.idle_exits))
   }

   /// Has the message box's `uploads` answer `cards`.
   pub fn wait_uploads(&self, cards: String) {
      self.with(|state| state.uploads = cards);
   }

   /// Has the message box's `get-draft` answer `draft`.
   pub fn hold_draft(&self, draft: serde_json::Value) {
      self.with(|state| state.in_box = draft);
   }

   /// What the message box was asked since the last call.
   pub fn composer_calls(&self) -> Vec<(String, serde_json::Value)> {
      self.with(|state| std::mem::take(&mut state.composer))
   }

   pub fn quiet_jumps(&self) -> usize {
      self.with(|state| state.quiet_jumps)
   }

   pub fn select_text(&self, text: &str) {
      self.with(|state| state.selected = Some(text.to_owned()));
   }

   pub fn surface_calls(&self, area: Surface) -> Vec<(String, serde_json::Value)> {
      self.with(|state| {
         state
            .surface_calls
            .iter()
            .filter(|(called, ..)| *called == area)
            .map(|(_, op, args)| (op.clone(), args.clone()))
            .collect()
      })
   }

   pub fn threaded(&self) -> Vec<u64> {
      self.with(|state| state.threaded.clone())
   }

   pub fn reactors(&self, message: &str, key: &str) -> Vec<String> {
      self.with(|state| {
         state
            .reactors
            .get(&(message.to_owned(), key.to_owned()))
            .cloned()
            .unwrap_or_default()
      })
   }

   pub fn skipped_sounds(&self) -> usize {
      self.with(|state| state.skipped)
   }

   pub fn skipping_sounds(&self) -> usize {
      self.with(|state| state.skipping)
   }

   pub fn shared(&self, key: &str) -> Option<serde_json::Value> {
      self.with(|state| state.shared.get(key).cloned())
   }

   pub fn offer_shared(&self, plugin: &str, key: &str, on: bool, value: serde_json::Value) {
      self.with(|state| {
         state
            .offered
            .insert((plugin.to_owned(), key.to_owned()), (on, value));
      });
   }

   pub fn place_message(&self, message: u64, bounds: serde_json::Value) {
      self.with(|state| state.bounds.insert(message, bounds));
   }

   pub fn see_games(&self, games: serde_json::Value) {
      self.with(|state| state.seen_games = games);
   }

   pub fn theme(&self) -> Option<String> {
      self.with(|state| state.theme.clone())
   }

   pub fn toolbox(&self) -> serde_json::Value {
      self.with(|state| state.toolbox.clone())
   }

   pub fn themes(&self) -> serde_json::Value {
      self.with(|state| state.themes.clone())
   }

   pub fn hold_themes(&self, themes: serde_json::Value) {
      self.with(|state| state.themes = themes);
   }

   pub fn button_text(&self) -> Option<String> {
      self.with(|state| state.beside.clone())
   }

   pub fn playing(&self) -> Vec<(u64, serde_json::Value)> {
      self.with(|state| {
         state
            .playing
            .iter()
            .map(|(id, _, args)| (*id, args.clone()))
            .collect()
      })
   }

   pub fn notices(&self) -> Vec<(u64, String, serde_json::Value)> {
      self.with(|state| state.notices.clone())
   }

   /// Takes notice `id` off the screen, answering whether it was there.
   pub fn drop_notice(&self, id: u64) -> bool {
      self.with(|state| {
         let before = state.notices.len();
         state.notices.retain(|(shown, ..)| *shown != id);
         state.notices.len() < before
      })
   }

   pub fn fields(&self) -> serde_json::Value {
      self.with(|state| state.fields.values().next().cloned().unwrap_or_default())
   }

   pub fn header(&self) -> Vec<serde_json::Value> {
      self.with(|state| state.header.iter().map(|(_, button)| button.clone()).collect())
   }

   pub fn cards(&self) -> Vec<(u64, Option<String>, PageSpec)> {
      self.with(|state| state.cards.clone())
   }

   /// The node trees in Discord's own boxes, by page.
   pub fn boxed(&self) -> Vec<(u64, BoxPlace, PageSpec)> {
      self.with(|state| state.boxed.clone())
   }

   /// Takes sound `id` out of what plays, answering whether it was there.
   pub fn finish(&self, id: u64) -> bool {
      self.with(|state| {
         let before = state.playing.len();
         state.playing.retain(|(playing, ..)| *playing != id);
         state.playing.len() < before
      })
   }

   fn has_surface(&self, line: String, area: Surface) -> Result<(), SurfaceError> {
      let lacking = self.with(|state| state.lacking.contains(&area));
      self.asked(line, |host| {
         match (area, host) {
            _ if lacking => Err(SurfaceError::NotOnThisPlatform),
            (
               Surface::Audio
               | Surface::Composer
               | Surface::Games
               | Surface::Menus
               | Surface::Notices
               | Surface::PluginStore
               | Surface::Presence
               | Surface::Profile
               | Surface::Reactions
               | Surface::Decorations
               | Surface::SettingsPages,
               Host::Linux | Host::Macos | Host::Windows,
            )
            | (Surface::Window, Host::Linux | Host::Windows) => Ok(()),
            _ => Err(SurfaceError::NotOnThisPlatform),
         }
      })
   }

   /// What was staged since the last call.
   pub fn staged(&self) -> Vec<(u64, bool, Vec<PathBuf>)> {
      self.with(|state| std::mem::take(&mut state.staged))
   }

   pub fn without_upload_tray(&self) {
      self.with(|state| state.no_tray = true);
   }

   pub fn without_boxes(&self) {
      self.with(|state| state.no_boxes = true);
   }

   pub fn plain_dm_list(&self) {
      self.with(|state| state.plain_dm_list = true);
   }

   pub fn pin_menu(&self) -> serde_json::Value {
      self.with(|state| std::mem::take(&mut state.pin_menu))
   }

   /// What was drawn since the last call.
   pub fn emojis(&self) -> Vec<String> {
      self.with(|state| std::mem::take(&mut state.emojis))
   }

   pub fn tweaks(&self) -> Vec<Tweak> {
      self.with(|state| state.tweaks.iter().map(|(_, tweak)| *tweak).collect())
   }

   pub fn folder_icon(&self, folder: u64) -> Option<String> {
      self.with(|state| {
         state
            .icons
            .iter()
            .rev()
            .find(|(_, id, _)| *id == folder)
            .map(|(_, _, url)| url.clone())
      })
   }

   pub fn hidden(&self) -> Vec<String> {
      self.with(|state| state.hidden.iter().map(|(_, id)| id.clone()).collect())
   }

   pub fn looks(&self) -> Vec<Look> {
      self.with(|state| state.looks.iter().map(|(_, look)| look.clone()).collect())
   }

   pub fn banners(&self) -> Vec<app::Banner> {
      self.with(|state| state.banners.clone())
   }

   pub fn recorders(&self) -> Vec<u64> {
      self.with(|state| state.voice.clone())
   }

   pub fn opened(&self) -> Vec<String> {
      self.with(|state| state.opened.clone())
   }

   pub fn copied(&self) -> Vec<String> {
      self.with(|state| state.copied.clone())
   }

   pub fn composed(&self) -> Vec<String> {
      self.with(|state| state.composed.clone())
   }

   pub fn draft(&self, channel: Option<u64>) -> Option<String> {
      self.with(|state| {
         let channel = channel.or_else(|| state.discord.open())?;
         state
            .discord
            .shows_composer(channel, state.host.desktop())
            .then(|| state.drafts.get(&channel).cloned().unwrap_or_default())
      })
   }

   pub fn type_message(&self, text: &str) {
      self.with(|state| {
         if let Some(channel) = state.discord.open() {
            state.drafts.insert(channel, text.to_owned());
         }
      });
   }

   /// Whether a picker or a recording has an answer waiting.
   pub fn picks_waiting(&self) -> bool {
      self.with(|state| {
         !state.picks.is_empty() || !state.pressing.is_empty() || state.path.is_some()
      })
   }

   pub fn pick(&self, option: u32) {
      self.with(|state| state.picks.push_back(option));
   }

   pub fn hold(&self, held: HeldKeys) {
      self.with(|state| state.held = held);
   }

   /// Shows or leaves the plugin's own settings page.
   pub fn show_settings(&self, shown: bool) {
      self.with(|state| state.settings = shown);
   }

   /// Has the user press `keys` at the next shortcut recording.
   pub fn press_next(&self, keys: ShortcutSpec) {
      self.with(|state| state.pressing.push_back(keys));
   }

   /// The shortcuts the plugins hold while Discord is focused, oldest first.
   pub fn shortcuts(&self) -> Vec<(u64, ShortcutSpec)> {
      self.with(|state| state.shortcuts.clone())
   }

   /// The global shortcuts the plugins hold, oldest first.
   pub fn global_shortcuts(&self) -> Vec<(u64, ShortcutSpec)> {
      self.with(|state| state.global.clone())
   }

   pub fn toasts(&self) -> Vec<String> {
      self.with(|state| state.toasts.clone())
   }

   fn keep(&self, what: String) {
      self.with(|state| state.kept.insert(what));
   }

   fn free(&self, what: &str) {
      self.with(|state| state.kept.remove(what));
   }

   fn set(&self, what: String, on: bool) {
      if on {
         self.keep(what);
      } else {
         self.free(&what);
      }
   }

   /// What the plugins registered with the platform and have not taken back.
   pub fn kept(&self) -> BTreeSet<String> {
      self.with(|state| state.kept.clone())
   }

   /// Records `line` for an optional call, including refusals in the trace.
   fn asked<Error>(
      &self,
      line: String,
      check: impl FnOnce(Host) -> Result<(), Error>,
   ) -> Result<(), Error> {
      self.with(|state| {
         let result = check(state.host);
         state.trace.push(if result.is_ok() {
            line
         } else {
            format!("{line} refused")
         });
         result
      })
   }

   pub fn trace(&self) -> Vec<String> {
      self.with(|state| state.trace.clone())
   }
}

/// The parts of a decoration `host` draws.
fn decoration_parts(host: Host) -> Vec<&'static str> {
   let anywhere = [
      "content-pieces",
      "tooltip",
      "panel-tooltip",
      "stacked",
      "before",
      "badge",
      "cards",
      "images",
      "pins",
      "pin-menu",
      "gif-multi-select",
      "menu-sliders",
      "versions",
      "row-opacity",
      "boxes",
   ];
   // Discord's Mac build is arm64, whose name builders stay unhooked.
   let named = [
      "after-time",
      "name",
      "name-color",
      "reply-name",
      "mention-name",
      "hide-tag",
      "media-blur",
      "text-blur",
      "viewer-menu",
      "header-pill",
      "header-menu",
   ];
   let named = (!matches!(host, Host::Macos)).then_some(named);
   anywhere
      .into_iter()
      .chain(named.into_iter().flatten())
      .collect()
}

impl Platform for Recorder {
   fn pressable_decorations(&self, decoration: Decoration) -> bool {
      matches!(decoration, Decoration::IncomingCall | Decoration::AuthorName)
   }

   fn publish_presence(&self, application: &str) -> Result<(), DiscordError> {
      record(format!("publish_presence {application}"));
      Err(DiscordError::NotOnThisPlatform)
   }

   fn send(&self, request: &Request) -> Result<Response, FetchError> {
      record(format!("http {} {}", request.method, request.url));
      self.with(|state| {
         state.fetched.push(request.url.clone());
         state.raw.push(RawRequest {
            method:  request.method.clone(),
            url:     request.url.clone(),
            headers: request.headers.clone(),
            body:    request.body.clone().unwrap_or_default(),
            user:    None,
         });
         if let Some(user) = state.switch.take() {
            state.front = user;
         }
      });
      if let Some(deliver) = self.with(|state| state.fetch.take()) {
         deliver();
      }
      self.with(|state| {
         state
            .web
            .iter()
            .rev()
            .find(|(url, ..)| request.url.starts_with(url))
            .map(|(_, reply)| {
               Response {
                  status:  reply.status,
                  headers: reply.headers.clone(),
                  body:    reply.body.clone(),
               }
            })
            .ok_or_else(|| {
               FetchError::Platform {
                  url:     request.url.clone(),
                  message: "the scenario has no answer".to_owned(),
               }
            })
      })
   }

   fn drawn_message(&self, id: u64) -> Option<Arc<str>> {
      self.with(|state| {
         let (known, json) = state.drawn.as_ref()?;
         (state.host.desktop() && *known == id).then(|| Arc::clone(json))
      })
   }

   fn query(&self, database: &Path, sql: &str, args: &[String]) -> Result<Rows, StoreError> {
      record(format!("query {sql}"));
      let messages = sql.contains("FROM messages");
      let after = if messages {
         self
            .with(|state| state.query.take())
            .map(|[before, after]| {
               before();
               after
            })
      } else {
         None
      };
      if let Some((_, deliver)) =
         self.with(|state| state.reading.take_if(|(from, _)| sql.contains(from.as_str())))
      {
         deliver();
      }
      if self.with(|state| state.unread.iter().any(|from| sql.contains(from))) {
         return Err(StoreError::Sql {
            message: "database is locked".to_owned(),
         });
      }
      // A concurrent plugin query must not rebuild the fixture under this read.
      let result = self.with(|state| {
         if database.ends_with(format!("{ACCOUNT}/cache.sqlite")) {
            state.discord.save(database)?;
            // This read sees the snapshot already on disk. Make the row
            // available to the next reader before releasing the lock.
            if messages && let Some((key, value)) = state.discord.late_message.take() {
               state.discord.cached.insert(key, value);
            }
         }
         phoenix_runtime::store::sqlite(database, sql, args)
      });
      if let Some(deliver) = after {
         deliver();
      }
      result
   }

   fn discord(
      &self,
      method: &str,
      path: &str,
      headers: Vec<(String, String)>,
      body: Vec<u8>,
   ) -> Result<Response, DiscordError> {
      let front = self.with(|state| state.front);
      self.discord_as(front, method, path, headers, body)
   }

   fn discord_as(
      &self,
      user: u64,
      method: &str,
      path: &str,
      headers: Vec<(String, String)>,
      body: Vec<u8>,
   ) -> Result<Response, DiscordError> {
      // A phone runs the account in front alone.
      if self.with(|state| !state.host.desktop() && state.front != user) {
         return Err(DiscordError::NoSession);
      }
      record(format!(
         "discord {method} {path} {}",
         String::from_utf8_lossy(&body)
      ));
      let request = Api::parse(method, path, &body).ok_or(DiscordError::Unsupported)?;
      drop(NETWORK.lock().unwrap_or_else(PoisonError::into_inner));
      self.with(|state| {
         state.raw.push(RawRequest {
            method: method.to_owned(),
            url: path.to_owned(),
            headers,
            body,
            user: Some(user),
         });
      });
      if let Some(deliver) = self.with(|state| state.answer.take()) {
         deliver();
      }
      // A scripted reply wins, so a scenario can make even the requests the
      // fake Discord answers itself fail.
      let scripted = self.with(|state| {
         state
            .replies
            .iter()
            .rev()
            .find(|reply| reply.request == request)
            .map(|reply| (reply.status, reply.body.clone()))
      });
      // What the fake Discord answers itself.
      let read = match request {
         Api::FavoriteGifs => Some(self.with(|state| state.discord.favorites_reply())),
         Api::ServerCounts => Some(self.with(|state| state.discord.counted_reply())),
         Api::Sessions => Some(self.with(|state| state.discord.sessions_reply())),
         _ => None,
      };
      let Some((status, body)) = scripted else {
         if let Some(body) = read {
            return Ok(Response {
               status: 200,
               headers: Vec::new(),
               body,
            });
         }
         self.with(|state| state.requests.push(request));
         return Err(DiscordError::NoSession);
      };

      let answer = request.answer();
      self.with(|state| state.requests.push(request));
      Ok(Response {
         status:  i32::from(status),
         headers: Vec::new(),
         // A body given wins; a plain 200 gets what the fake Discord or the
         // request's own answer would hold; other statuses come bare.
         body:    match (status, body) {
            (_, Some(body)) => body,
            (200, None) => read.unwrap_or(answer),
            _ => Vec::new(),
         },
      })
   }

   fn authorize(&self, _request: &Authorization) -> Result<String, DiscordError> {
      Err(DiscordError::Unsupported)
   }

   fn secret(&self, plugin: &str, name: &str) -> Result<Option<String>, SecretError> {
      let key = (plugin.to_owned(), name.to_owned());
      Ok(self.with(|state| state.secrets.get(&key).cloned()))
   }

   fn set_secret(
      &self,
      plugin: &str,
      name: &str,
      value: Option<&str>,
   ) -> Result<(), SecretError> {
      let key = (plugin.to_owned(), name.to_owned());
      self.with(|state| {
         match value {
            Some(value) => state.secrets.insert(key, value.to_owned()),
            None => state.secrets.remove(&key),
         }
      });
      Ok(())
   }

   fn mark_read(&self, guilds: &[u64]) -> Result<(), DiscordError> {
      self.asked(format!("mark_read {guilds:?}"), |host| {
         host.desktop().then_some(()).ok_or(DiscordError::NotOnThisPlatform)
      })?;

      self.with(|state| state.discord.ack(guilds));
      Ok(())
   }

   fn set_game_activity(&self, shown: bool) -> Result<(), DiscordError> {
      self.asked(format!("set_game_activity {shown}"), |host| {
         host.desktop().then_some(()).ok_or(DiscordError::NotOnThisPlatform)
      })?;

      self.with(|state| state.discord.set_shows_game(shown));
      Ok(())
   }

   fn set_account_switch(&self, key: &str, on: bool) -> Result<(), DiscordError> {
      self.asked(format!("set_account_switch {key} {on}"), |host| {
         host.desktop().then_some(()).ok_or(DiscordError::NotOnThisPlatform)
      })?;

      self.with(|state| state.discord.set_switch(key, on))
   }

   fn set_account_text(&self, key: &str, text: &str) -> Result<(), DiscordError> {
      self.asked(format!("set_account_text {key} {text}"), |host| {
         host.desktop().then_some(()).ok_or(DiscordError::NotOnThisPlatform)
      })?;

      self.with(|state| {
         if let Some(left) = state.refusals.checked_sub(1) {
            state.refusals = left;
            return Err(DiscordError::NoSession);
         }
         state.discord.set_text(key, text)
      })
   }

   fn share_screen(&self, source: &str, sound: Option<bool>) -> Result<(), DiscordError> {
      self.asked(
         format!("share_screen {source:?} {sound:?}"),
         Host::windows_share,
      )?;
      phoenix_runtime::discord::check_share_source(source)?;
      self.with(|state| {
         let go_live = state.discord.go_live();
         if sound.is_some() && go_live.missed {
            return Err(DiscordError::NotInBuild {
               what: "Go Live's sound flag",
            });
         }
         go_live.share(source, sound.unwrap_or(true));
         Ok(())
      })
   }

   fn stop_stream(&self, key: &str) -> Result<(), DiscordError> {
      self.asked(format!("stop_stream {key:?}"), Host::windows_share)?;
      phoenix_runtime::discord::check_stream_key(key)?;
      self.with(|state| state.discord.go_live().stop(key));
      Ok(())
   }

   fn last_share(&self) -> Option<Share> {
      self.with(|state| {
         matches!(state.host, Host::Windows)
            .then(|| state.discord.go_live().last())
            .flatten()
      })
   }

   fn cursor_screen(&self) -> Option<String> {
      self.with(|state| {
         matches!(state.host, Host::Windows)
            .then(|| state.discord.go_live().cursor.clone())
            .flatten()
      })
   }

   fn share_sources(&self) -> Result<ShareSources, DiscordError> {
      self.asked("share_sources".to_owned(), Host::windows_share)?;
      Ok(self.with(|state| state.discord.go_live().sources.clone()))
   }

   fn voice(&self, action: VoiceAction) -> Result<(), DiscordError> {
      self.asked(format!("voice {action:?}"), |host| {
         host.desktop().then_some(()).ok_or(DiscordError::NotOnThisPlatform)
      })
   }

   fn front_account(&self) -> FrontAccount {
      self.with(|state| FrontAccount::User(state.front))
   }

   fn only_account(&self, user: u64) -> bool {
      self.with(|state| !state.parallel && state.front == user)
   }

   fn init(&self, _ctx: &Ctx<'_>) -> rquickjs::Result<()> {
      Ok(())
   }

   fn api<'js>(
      &self,
      _ctx: &Ctx<'js>,
      _plugin: &str,
      _permissions: &Permissions,
      _api: &Object<'js>,
      _messages: &Object<'js>,
   ) -> rquickjs::Result<()> {
      Ok(())
   }

   fn unload(&self, _ctx: &Ctx<'_>, _plugin: &str) {}

   fn staff(&self, _image: &'static Image<'static>) {}

   fn gateway(&self, _store: *mut c_void) {}

   fn deliver(&self, event: &str, data: &str, _expires: Instant) {
      if event == "MESSAGE_CREATE"
         && let Some(answer) = answer(data)
      {
         self.with(|state| state.toasts.push(answer));
      }
   }

   fn started(&self, _first_run: bool, _plugins: &[String]) {}

   fn here(&self) -> Here {
      self.with(|state| {
         Here {
            channel: state.discord.open().map(|channel| channel.to_string()),
            guild: state.discord.open_server().map(|server| server.to_string()),
            ..Here::default()
         }
      })
   }

   fn refresh(&self) {}

   fn toast(&self, message: &str) {
      record(format!("toast {message:?}"));
      self.with(|state| state.toasts.push(message.to_owned()));
   }

   fn notify(&self, _notice: Notice<'_>) {
      record("notify".to_owned());
   }

   fn banner(&self, plugin: &str, banner: Banner<'_>) {
      let Banner {
         title, body, link, ..
      } = banner;
      let link = link.map(|link| link.url);
      record(format!("banner {plugin:?} {title:?} {body:?} {link:?}"));
      let shown = app::Banner {
         title: title.to_owned(),
         body:  body.unwrap_or_default().to_owned(),
         link:  link.map(str::to_owned),
      };
      self.with(|state| state.banners.push(shown));
   }

   fn action_added(&self, action: &WasmAction) -> Result<(), UiRefusal> {
      let line = format!(
         "action_added {} {:?} {:?} conditional={}",
         action.plugin, action.target, action.row.label, action.conditional
      );

      self.asked(line, |host| {
         if !host.desktop() {
            action.target.on_mobile()
         } else if action.target == MenuTarget::Attach && matches!(host, Host::Macos) {
            Err(UiRefusal::NotOnThisPlatform)
         } else {
            Ok(())
         }
      })?;

      self.keep(format!("action {}", action.id));
      self.with(|state| {
         state.actions.push((
            action.target,
            action.row.label.clone(),
            action
               .children
               .iter()
               .map(|choice| choice.label.clone())
               .collect(),
            action.id,
         ));
      });
      Ok(())
   }

   fn decorator_added(&self, decorator: &WasmDecorator) {
      record(format!(
         "decorator_added {} {:?} priority={}",
         decorator.plugin, decorator.decoration, decorator.priority
      ));
      self.keep(format!("decorator {}", decorator.id));
   }

   fn redecorate(&self, decorator: &WasmDecorator, id: Option<u64>) {
      record(format!(
         "redecorate {} {:?} priority={} {id:?}",
         decorator.plugin, decorator.decoration, decorator.priority
      ));
   }

   fn update_button(&self, id: u64, button: &ButtonSpec) {
      record(format!("update_button {id:?} {button:?}"));
      self.with(|state| {
         for (_, drawn, known) in &mut state.buttons {
            if *known == id {
               drawn.clone_from(button);
            }
         }
      });
   }

   fn unmount(&self, id: u64) {
      record(format!("unmount {id:?}"));
      self.free(&format!("button {id}"));
      self.with(|state| {
         state.icons.retain(|(held, ..)| *held != id);
         state.buttons.retain(|(.., held)| *held != id);
      });
   }

   fn remove_shortcut(&self, id: u64) {
      record(format!("remove_shortcut {id:?}"));
      self.free(&format!("shortcut {id}"));
      self.with(|state| state.shortcuts.retain(|(held, _)| *held != id));
   }

   fn voice_status(&self) -> Result<(), UiRefusal> {
      let bare = self.with(|state| state.bare_voice);
      self.asked("voice_status".to_owned(), |host| {
         host.desktop_ui()?;
         if bare {
            return Err(UiRefusal::NotFoundInThisBuild);
         }
         Ok(())
      })
   }

   fn show_voice_status(&self, id: u64, text: Option<&str>) {
      record(format!("show_voice_status {id:?} {text:?}"));
      self.set(format!("voice status {id}"), text.is_some());
      self.with(|state| {
         if let Some(text) = text {
            state.voice_status.insert(id, text.to_owned());
         } else {
            state.voice_status.remove(&id);
         }
      });
   }

   fn show_user_panel(&self, id: u64, panel: Option<&PanelSpec>) {
      record(format!("show_user_panel {id:?} {panel:?}"));
      match panel {
         Some(_) => self.keep(format!("panel {id}")),
         None => self.free(&format!("panel {id}")),
      }
      self.with(|state| state.panel = panel.cloned());
   }

   fn remove_user_panel(&self, id: u64) {
      record(format!("remove_user_panel {id:?}"));
      self.free(&format!("panel {id}"));
      self.with(|state| state.panel = None);
   }

   fn set_dm_list(&self, id: u64, layout: DmListLayoutSpec) -> Result<(), UiRefusal> {
      self.asked(format!("set_dm_list {id:?}"), Host::desktop_ui)?;
      self.keep(format!("dm_list {id}"));
      self.with(|state| state.dm_list = Some((id, layout)));
      Ok(())
   }

   fn update_dm_list(&self, id: u64, layout: DmListLayoutSpec) {
      record(format!("update_dm_list {id:?}"));
      self.with(|state| {
         if let Some((held, current)) = &mut state.dm_list
            && *held == id
         {
            *current = layout;
         }
      });
   }

   fn remove_dm_list(&self, id: u64) {
      record(format!("remove_dm_list {id:?}"));
      self.free(&format!("dm_list {id}"));
      self.with(|state| state.dm_list.take_if(|(held, _)| *held == id));
   }

   fn update_page(&self, id: u64, page: &PageSpec) {
      record(format!("update_page {id:?} {page:?}"));
      self.with(|state| {
         if let Some(card) = state.cards.iter_mut().find(|(card, ..)| *card == id) {
            card.2 = page.clone();
         } else if let Some(boxed) = state.boxed.iter_mut().find(|(held, ..)| *held == id) {
            boxed.2 = page.clone();
         } else {
            state.page = Some((id, page.clone()));
         }
      });
   }

   fn close_page(&self, id: u64) {
      record(format!("close_page {id:?}"));
      self.free(&format!("page {id}"));
      self.with(|state| {
         state.cards.retain(|(card, ..)| *card != id);
         state.boxed.retain(|(held, ..)| *held != id);
         state.page.take_if(|(open, _)| *open == id);
      });
   }

   fn command_removed(&self, id: u64) {
      record(format!("command_removed {id:?}"));
      self.free(&format!("command {id}"));
   }

   fn let_go(&self, holding: Holding) {
      record(format!("let_go {holding:?}"));
      self.free(&format!("{holding:?}"));
      self.with(|state| {
         match holding {
            Holding::StreamCodecs(id) => phoenix_runtime::codecs::release(id),
            Holding::Tweak(held) => {
               state.tweaks.retain(|(id, _)| *id != held);
               state.sounds.retain(|sound| sound.held != held);
            },
            Holding::Hidden(held) => state.hidden.retain(|(id, _)| *id != held),
         }
      });
   }

   fn pickers(&self, picker: Picker, on: bool) {
      record(format!("pickers {picker:?} {on:?}"));
      self.set(format!("picker {picker:?}"), on);
   }

   fn drop_look(&self, id: u64) {
      record(format!("drop_look {id:?}"));
      self.free(&format!("look {id}"));
      self.with(|state| state.looks.retain(|(known, _)| *known != id));
   }

   fn action_removed(&self, action: &WasmAction) {
      record(format!("action_removed {action:?}"));
      self.free(&format!("action {}", action.id));
      self.with(|state| {
         state.actions.retain(|(.., id)| *id != action.id);
         state.placed.remove(&action.id);
      });
   }

   fn place_action(&self, id: u64, side: MenuSide, row: &str) -> Result<(), UiRefusal> {
      self.asked(format!("action_placed {side:?} {row:?}"), |host| {
         if host.desktop() {
            capabilities::on_desktop_beside(row)
         } else {
            side.on_mobile(row)
         }
      })?;
      let place = Placement {
         side,
         row: row.to_owned(),
      };
      self.with(|state| state.placed.insert(id, place));
      Ok(())
   }

   fn gif_action_removed(&self, action: &WasmGifAction) {
      record(format!("gif_action_removed {action:?}"));
      self.free(&format!("gif action {}", action.id));
   }

   fn media_action_removed(&self, action: &WasmMediaAction) {
      record(format!("media_action_removed {action:?}"));
      self.free(&format!("media action {}", action.id));
      self.with(|state| state.media.retain(|(_, id)| *id != action.id));
   }

   fn completions_removed(&self, id: u64) {
      record(format!("completions_removed {id:?}"));
      self.free(&format!("completions {id}"));
   }

   fn supports_decoration(&self, decoration: Decoration) -> Result<(), UiRefusal> {
      self.with(|state| {
         match (decoration, state.host) {
            (Decoration::TimeoutTooltip, Host::Linux | Host::Windows) => Ok(()),
            (Decoration::TimeoutTooltip, _) => Err(UiRefusal::NotOnThisPlatform),
            _ => Ok(()),
         }
      })
   }

   fn decorator_removed(&self, decorator: &WasmDecorator) {
      record(format!("decorator_removed {decorator:?}"));
      self.free(&format!("decorator {}", decorator.id));
   }

   fn tab_removed(&self, tab: &WasmTab) {
      record(format!("tab_removed {tab:?}"));
      self.free(&format!("tab {}", tab.id));
   }

   fn mount_button(
      &self,
      plugin: &str,
      slot: MountSlot,
      id: u64,
      button: &ButtonSpec,
   ) -> Result<(), UiRefusal> {
      self.asked(
         format!("mount_button {plugin:?} {slot:?} {id:?} {button:?}"),
         |host| {
            if !host.desktop() {
               MobileSlot::try_from(slot)?;
            }

            Ok(())
         },
      )?;

      self.keep(format!("button {id}"));
      self.with(|state| state.buttons.push((slot, button.clone(), id)));
      Ok(())
   }

   fn set_folder_icon(&self, id: u64, folder: u64, url: &str) -> Result<(), UiRefusal> {
      self.asked(
         format!("set_folder_icon {id:?} {folder:?} {url:?}"),
         Host::desktop_ui,
      )?;
      self.with(|state| state.icons.push((id, folder, url.to_owned())));
      Ok(())
   }

   fn add_selection_button(&self, id: u64, icon: &IconSpec) -> Result<(), UiRefusal> {
      self.asked(format!("add_selection_button {id} {icon:?}"), Host::windows_ui)?;
      self.keep(format!("button {id}"));
      Ok(())
   }

   fn add_shortcut(&self, id: u64, shortcut: ShortcutSpec) -> Result<(), UiRefusal> {
      self.asked(
         format!("add_shortcut {id:?} {shortcut:?}"),
         Host::desktop_ui,
      )?;

      self.keep(format!("shortcut {id}"));
      self.with(|state| state.shortcuts.push((id, shortcut)));
      Ok(())
   }

   fn repeat_shortcut(&self, id: u64, on: bool) -> Result<(), UiRefusal> {
      self.asked(format!("repeat_shortcut {id:?} {on}"), Host::desktop_ui)
   }

   fn add_global_shortcut(&self, id: u64, shortcut: ShortcutSpec) -> Result<(), UiRefusal> {
      self.asked(
         format!("add_global_shortcut {id:?} {shortcut:?}"),
         Host::windows_ui,
      )?;
      self.keep(format!("global shortcut {id}"));
      self.with(|state| state.global.push((id, shortcut)));
      Ok(())
   }

   fn remove_global_shortcut(&self, id: u64) {
      record(format!("remove_global_shortcut {id:?}"));
      self.free(&format!("global shortcut {id}"));
      self.with(|state| state.global.retain(|(held, _)| *held != id));
   }

   fn record_shortcut(&self, owner: &str, _timeout: Duration) -> Result<ShortcutWait, UiRefusal> {
      self.asked(format!("record_shortcut {owner:?}"), Host::windows_ui)?;
      // Desktop records only while the plugin's own settings page is open.
      if !self.with(|state| std::mem::take(&mut state.settings)) {
         return Err(UiRefusal::Failed);
      }
      // With nothing pressed the recording runs out, as it does after its
      // timeout, and Escape alone cancels it as Windows does.
      let pressed = self
         .with(|state| state.pressing.pop_front())
         .filter(|pressed| {
            &*pressed.key != "escape" || pressed.ctrl || pressed.shift || pressed.alt
         });
      Ok((0, Box::new(move || pressed)))
   }

   fn user_panels(&self) -> Result<(), UiRefusal> {
      self.asked("user_panels".to_owned(), Host::desktop_ui)
   }

   fn open_button_menu(&self, id: u64, button: u64, page: &PageSpec) -> Result<(), UiRefusal> {
      self.asked(format!("open_button_menu {id:?} {button:?}"), Host::desktop_ui)?;
      self.open_page(id, page)
   }

   fn open_page(&self, id: u64, page: &PageSpec) -> Result<(), UiRefusal> {
      record(format!("open_page {id:?} {page:?}"));
      self.keep(format!("page {id}"));
      self.with(|state| state.page = Some((id, page.clone())));
      Ok(())
   }

   fn open_floating_panel(
      &self,
      id: u64,
      page: &PageSpec,
      look: &FloatingPanelLook,
   ) -> Result<(), UiRefusal> {
      if !look.overlay {
         return Err(UiRefusal::NotOnThisPlatform);
      }
      self.asked(format!("open_overlay {id:?} {}", look.dim), Host::desktop_ui)?;
      self.keep(format!("page {id}"));
      self.with(|state| state.page = Some((id, page.clone())));
      Ok(())
   }

   fn mount_settings_nodes(
      &self,
      id: u64,
      plugin: &str,
      place: Option<&str>,
      page: &PageSpec,
   ) -> Result<(), UiRefusal> {
      let lacking = self.with(|state| state.lacking.contains(&Surface::SettingsPages));
      self.asked(
         format!("mount_settings_nodes {id:?} {plugin:?} {place:?} {page:?}"),
         |host| {
            if lacking {
               return Err(UiRefusal::NotOnThisPlatform);
            }
            host.desktop_ui()
         },
      )?;
      self.keep(format!("page {id}"));
      self.with(|state| state.cards.push((id, place.map(str::to_owned), page.clone())));
      Ok(())
   }

   fn mount_user_panel(&self, id: u64, page: &PageSpec) -> Result<(), UiRefusal> {
      let plain = self.with(|state| state.plain_panels);
      self.asked(format!("mount_user_panel {id:?} {page:?}"), |host| {
         host.desktop_ui()?;
         if plain {
            return Err(UiRefusal::NotFoundInThisBuild);
         }
         Ok(())
      })?;
      self.keep(format!("page {id}"));
      self.with(|state| {
         state
            .cards
            .push((id, Some("user-panel".to_owned()), page.clone()));
      });
      Ok(())
   }

   fn mount_in_box(&self, id: u64, place: &BoxPlace, page: &PageSpec) -> Result<(), UiRefusal> {
      let lacking = self.with(|state| state.no_boxes);
      self.asked(format!("mount_in_box {id:?} {place:?} {page:?}"), |host| {
         if lacking {
            return Err(UiRefusal::NotFoundInThisBuild);
         }
         host.desktop_ui()
      })?;
      self.keep(format!("page {id}"));
      self.with(|state| state.boxed.push((id, place.clone(), page.clone())));
      Ok(())
   }

   fn insert_composer(
      &self,
      target: Option<phoenix_runtime::ComposerTarget>,
      text: &str,
   ) -> Result<(), UiRefusal> {
      record(format!("insert_composer {text:?}"));
      self.with(|state| {
         let id = target
            .map(|t| t.channel)
            .or_else(|| state.discord.open())
            .ok_or(UiRefusal::Failed)?;
         if !state.discord.shows_composer(id, state.host.desktop()) {
            return Err(UiRefusal::Failed);
         }
         state.drafts.entry(id).or_default().push_str(text);
         state.composed.push(text.to_owned());
         Ok(())
      })
   }

   fn composer_visible(&self, target: phoenix_runtime::ComposerTarget) -> bool {
      self.with(|state| {
         !std::mem::take(&mut state.discord.miss_composer_check)
            && state
               .discord
               .shows_composer(target.channel, state.host.desktop())
      })
   }

   fn composer_text(&self, target: Option<phoenix_runtime::ComposerTarget>) -> Option<String> {
      record("composer_text".to_owned());
      self.draft(target.map(|t| t.channel))
   }

   fn start_gesture(&self, message: u64, gesture: Gesture) -> Result<(), UiRefusal> {
      record(format!("start_gesture {message} {gesture:?}"));
      Ok(())
   }

   fn record_voice(&self, channel: u64) -> Result<(), UiRefusal> {
      self.with(|state| {
         if !matches!(state.host, Host::Linux | Host::Windows) {
            return Err(UiRefusal::NotOnThisPlatform);
         }
         state.voice.push(channel);
         Ok(())
      })
   }

   fn command_added(&self, command: &WasmCommand) -> Result<(), CommandRefusal> {
      record(format!("command_added {command:?}"));
      self.keep(format!("command {}", command.id));
      Ok(())
   }

   fn copy(&self, text: &str) -> Result<(), UiRefusal> {
      record(format!("copy {text:?}"));
      self.with(|state| state.copied.push(text.to_owned()));
      Ok(())
   }

   fn open_url(&self, url: &str) -> Result<(), UiRefusal> {
      record(format!("open_url {url:?}"));
      self.with(|state| state.opened.push(url.to_owned()));
      Ok(())
   }

   fn double_taps(&self, on: bool) -> Result<(), UiRefusal> {
      record(format!("double_taps {on:?}"));
      self.set("double taps".to_owned(), on);
      Ok(())
   }

   fn image_lens(&self, lens: Option<(u64, ImageLens)>) -> Result<(), UiRefusal> {
      if let Some((_, lens)) = lens {
         self.asked(format!("image_lens {lens:?}"), |host| {
            match host {
               Host::Windows => Ok(()),
               Host::Linux if !lens.nearest => Ok(()),
               _ => Err(UiRefusal::NotOnThisPlatform),
            }
         })?;
      }
      self.set("image lens".to_owned(), lens.is_some());
      self.with(|state| state.lens = lens);
      Ok(())
   }

   fn message_clicks(&self, on: bool) -> Result<(), UiRefusal> {
      self.asked(format!("message_clicks {on:?}"), |_| Ok(()))?;
      self.set("message clicks".to_owned(), on);
      Ok(())
   }

   fn keys_held(&self) -> Option<HeldKeys> {
      self.with(|state| matches!(state.host, Host::Linux | Host::Windows).then_some(state.held))
   }

   fn window_focused(&self) -> Option<bool> {
      self.with(|state| {
         state
            .host
            .desktop()
            .then(|| state.discord.go_live().sources.front_window.is_none())
      })
   }

   fn voice_joins(&self, on: bool) -> Result<(), UiRefusal> {
      self.asked(format!("voice_joins {on:?}"), Host::desktop_ui)?;
      self.set("voice joins".to_owned(), on);
      Ok(())
   }

   fn themes(&self) -> Result<Vec<ThemeInfo>, LookError> {
      self.asked("themes".to_owned(), Host::desktop_look)?;
      Ok(Vec::new())
   }

   fn set_look(&self, id: u64, look: &Look) -> Result<(), LookError> {
      self.asked(format!("set_look {id:?} {look:?}"), Host::desktop_look)?;
      if let Look::ElementRules(css) = look {
         // The host logs what it can't read, which a plugin's own never is.
         let read = phoenix_themes::ThemeSpec::parse_css(css).elements();
         if let Some(problem) = read.problems.first() {
            return Err(LookError::Failed(problem.to_string()));
         }
         if read.is_empty() {
            return Err(LookError::Failed("the CSS has no element rules".to_owned()));
         }
      }
      self.keep(format!("look {id}"));
      self.with(|state| state.looks.push((id, look.clone())));
      Ok(())
   }

   fn open_themes_folder(&self) -> Result<(), LookError> {
      self.asked("open_themes_folder".to_owned(), Host::desktop_look)
   }

   fn show_folder(&self, _dir: &Path) -> Result<(), UiRefusal> {
      self.asked("show_folder".to_owned(), Host::desktop_ui)
   }

   fn save_path(&self, suggested: &str) -> Result<Option<PathBuf>, UiRefusal> {
      self.asked(format!("save_path {suggested}"), Host::desktop_ui)?;
      Ok(None)
   }

   fn font_families(&self) -> Result<Vec<String>, LookError> {
      self.asked("font_families".to_owned(), Host::desktop_look)?;
      Ok(FONTS.map(str::to_owned).into())
   }

   /// A file `font:<family>` stands for a font of that family.
   fn load_font(&self, bytes: Vec<u8>) -> Result<Vec<String>, LookError> {
      self.asked("load_font".to_owned(), Host::desktop_look)?;
      let family = std::str::from_utf8(&bytes)
         .ok()
         .and_then(|text| text.strip_prefix("font:"))
         .ok_or_else(|| LookError::Failed("not a TTF or OTF file".to_owned()))?;
      Ok(vec![family.to_owned()])
   }

   fn import_font(&self, plugin: &str) -> Result<bool, LookError> {
      self.asked(format!("import_font {plugin:?}"), Host::android_fonts)?;
      Ok(false)
   }

   fn set_face(&self, plugin: &str, face: Face) -> Result<(), LookError> {
      self.asked(format!("set_face {plugin:?} {face:?}"), Host::android_fonts)
   }

   fn restart(&self) -> Result<(), LookError> {
      self.asked("restart".to_owned(), |host| {
         if matches!(host, Host::Ios) {
            Err(LookError::NotOnThisPlatform)
         } else {
            Ok(())
         }
      })
   }

   fn open_choice(
      &self,
      title: Option<&str>,
      message: Option<&str>,
      options: &[ChoiceSpec],
   ) -> Result<phoenix_runtime::OpenChoice, UiRefusal> {
      record(format!("choose {title:?} {message:?} {options:?}"));
      let pick = self.with(|state| state.picks.pop_front());
      Ok(phoenix_runtime::OpenChoice {
         wait:    Box::new(move || Ok(pick)),
         dismiss: Box::new(|| {}),
      })
   }

   fn page_control(&self, control: PageControl) -> Result<(), UiRefusal> {
      self.asked(format!("page_control {control:?}"), |host| {
         if host.desktop() {
            Ok(())
         } else {
            control.on_mobile()
         }
      })
   }

   fn gif_action_added(&self, action: &WasmGifAction) -> Result<(), UiRefusal> {
      self.asked(format!("gif_action_added {action:?}"), Host::desktop_ui)?;
      self.keep(format!("gif action {}", action.id));
      Ok(())
   }

   fn media_action_added(&self, action: &WasmMediaAction) -> Result<(), UiRefusal> {
      self.asked(format!("media_action_added {action:?}"), Host::desktop_ui)?;
      self.keep(format!("media action {}", action.id));
      self.with(|state| state.media.push((action.row.label.clone(), action.id)));
      Ok(())
   }

   fn completions_added(&self, completions: WasmCompletions) -> Result<(), UiRefusal> {
      self.asked(
         format!("completions_added {completions:?}"),
         Host::desktop_ui,
      )?;

      self.keep(format!("completions {}", completions.id));
      Ok(())
   }

   fn tab_added(&self, tab: &WasmTab) -> Result<(), UiRefusal> {
      record(format!("tab_added {tab:?}"));
      self.keep(format!("tab {}", tab.id));
      Ok(())
   }

   fn show_tab(&self, tab: &WasmTab, user: u64, id: u64, page: &PageSpec) -> Result<(), UiRefusal> {
      record(format!("show_tab {tab:?} {user:?} {id:?} {page:?}"));
      Ok(())
   }

   fn sounds(&self) -> Result<Vec<String>, UiRefusal> {
      self.asked("sounds".to_owned(), Host::desktop_ui)?;
      Ok([
         "message1",
         "bit_message1",
         "halloween_message1",
         "call_calling",
         "call_ringing",
         "call_ringing_beat",
         "halloween_call_ringing",
         "winter_call_calling",
         "winter_call_ringing",
      ]
      .map(str::to_owned)
      .to_vec())
   }

   fn import_sound(&self, plugin: &str, name: &str) -> Result<bool, UiRefusal> {
      self.asked(format!("import_sound {plugin:?} {name:?}"), Host::desktop_ui)?;
      self.with(|state| {
         let picked = state.file.take().unwrap_or(Ok(false))?;
         if picked && !state.imported.iter().any(|sound| sound == name) {
            state.imported.push(name.to_owned());
         }
         Ok(picked)
      })
   }

   fn replace_sound(
      &self,
      plugin: &str,
      name: &str,
      source: SoundSource,
      volume: u8,
   ) -> Result<Holding, UiRefusal> {
      self.asked(
         format!("replace_sound {plugin:?} {name:?} {source:?} {volume}"),
         Host::desktop_ui,
      )?;
      let holding = self.with(|state| {
         if source == SoundSource::Imported && !state.imported.iter().any(|sound| sound == name) {
            return Err(UiRefusal::Failed);
         }
         let gone = |id: &String| !state.library.iter().any(|file| file.id == *id);
         if matches!(&source, SoundSource::File(id) if gone(id)) {
            return Err(UiRefusal::Failed);
         }
         let held = state.next();
         state.sounds.push(ReplacedSound {
            held,
            name: name.to_owned(),
            source,
            volume,
         });
         Ok(Holding::Tweak(held))
      })?;
      self.keep(format!("{holding:?}"));
      Ok(holding)
   }

   fn open_file(&self, title: &str, _: &[String]) -> Result<Option<PathBuf>, UiRefusal> {
      self.asked(format!("open_file {title:?}"), Host::desktop_ui)?;
      Ok(self.with(|state| state.path.take()))
   }

   fn sound_files(&self, plugin: &str) -> Result<Vec<SoundFile>, UiRefusal> {
      self.asked(format!("sound_files {plugin:?}"), Host::desktop_ui)?;
      Ok(self.with(|state| state.library.clone()))
   }

   fn add_sound_file(&self, plugin: &str) -> Result<Option<SoundFile>, UiRefusal> {
      self.asked(format!("add_sound_file {plugin:?}"), Host::desktop_ui)?;
      self.with(|state| {
         if !state.file.take().unwrap_or(Ok(false))? {
            return Ok(None);
         }
         let number = state.next();
         let file = SoundFile {
            id:   format!("{number} ding.mp3"),
            name: "ding.mp3".to_owned(),
         };
         state.library.push(file.clone());
         Ok(Some(file))
      })
   }

   fn keep_sound_file(
      &self,
      plugin: &str,
      name: &str,
      bytes: &[u8],
   ) -> Result<SoundFile, UiRefusal> {
      self.asked(
         format!("keep_sound_file {plugin:?} {name:?} {}", bytes.len()),
         Host::desktop_ui,
      )?;
      Ok(self.with(|state| {
         let number = state.next();
         let file = SoundFile {
            id:   format!("{number} {name}"),
            name: name.to_owned(),
         };
         state.library.push(file.clone());
         file
      }))
   }

   fn adopt_sound_file(&self, plugin: &str, name: &str) -> Result<Option<SoundFile>, UiRefusal> {
      self.asked(
         format!("adopt_sound_file {plugin:?} {name:?}"),
         Host::desktop_ui,
      )?;
      Ok(self.with(|state| {
         state.imported.iter().any(|sound| sound == name).then(|| {
            let number = state.next();
            let file = SoundFile {
               id:   format!("{number} {name}"),
               name: name.to_owned(),
            };
            state.library.push(file.clone());
            file
         })
      }))
   }

   fn delete_sound_file(&self, plugin: &str, id: &str) -> Result<(), UiRefusal> {
      self.asked(
         format!("delete_sound_file {plugin:?} {id:?}"),
         Host::desktop_ui,
      )?;
      self.with(|state| state.library.retain(|file| file.id != id));
      Ok(())
   }

   fn preview_sound(&self, plugin: &str, source: SoundSource, volume: u8) -> Result<(), UiRefusal> {
      self.asked(
         format!("preview_sound {plugin:?} {source:?} {volume}"),
         Host::desktop_ui,
      )
   }

   #[expect(clippy::too_many_lines, reason = "one arm per operation")]
   fn surface_call(&self, call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
      self.has_surface(format!("surface_call {:?} {}", call.area, call.op), call.area)?;
      let args: serde_json::Value = serde_json::from_str(call.args).map_err(|_| SurfaceError::Invalid)?;
      self.with(|state| {
         state
            .surface_calls
            .push((call.area, call.op.to_owned(), args.clone()));
      });
      match (call.area, call.op) {

         (Surface::Audio, "play") => {
            Ok(self.with(|state| {
               let id = state.next();
               state.playing.push((id, call.plugin.to_owned(), args));
               format!("{{\"id\":{id}}}")
            }))
         },
         (Surface::Audio, "skip-next") => {
            let sounds = args["sounds"].as_array().ok_or(SurfaceError::Invalid)?;
            self.with(|state| {
               let skips = usize::from(!sounds.is_empty());
               state.skipped += skips;
               state.skipping = (state.skipping + skips) * skips;
            });
            Ok("null".to_owned())
         },
         (Surface::Audio, "stop") => {
            let id = args["id"].as_u64().ok_or(SurfaceError::Invalid)?;
            self.with(|state| {
               let held = state
                  .playing
                  .iter()
                  .position(|(playing, plugin, _)| *playing == id && plugin == call.plugin)
                  .ok_or(SurfaceError::Invalid)?;
               state.playing.remove(held);
               Ok("null".to_owned())
            })
         },
         (Surface::Games, "seen") => Ok(self.with(|state| state.seen_games.to_string())),
         (Surface::Notices, "toast" | "notify" | "show-bar") => {
            Ok(self.with(|state| {
               let id = state.next();
               state.notices.push((id, call.op.to_owned(), args));
               format!("{{\"id\":{id}}}")
            }))
         },
         (Surface::Notices, "close") => {
            let id = args["id"].as_u64().ok_or(SurfaceError::Invalid)?;
            self.with(|state| state.notices.retain(|(shown, ..)| *shown != id));
            Ok("null".to_owned())
         },
         (Surface::SettingsPages, "add-header-button") => {
            self.with(|state| {
               match state
                  .header
                  .iter_mut()
                  .find(|(plugin, held)| plugin == call.plugin && held["id"] == args["id"])
               {
                  Some((_, held)) => *held = args,
                  None => state.header.push((call.plugin.to_owned(), args)),
               }
            });
            Ok("null".to_owned())
         },
         (Surface::SettingsPages, "remove-header-button") => {
            self.with(|state| {
               state
                  .header
                  .retain(|(plugin, held)| plugin != call.plugin || held["id"] != args["id"]);
            });
            Ok("null".to_owned())
         },
         (Surface::SettingsPages, "style-fields") => {
            self.with(|state| state.fields.insert(call.plugin.to_owned(), args["fields"].clone()));
            Ok("null".to_owned())
         },
         (Surface::PluginStore, "share") => {
            let key = args["key"].as_str().ok_or(SurfaceError::Invalid)?;
            self.with(|state| state.shared.insert(key.to_owned(), args["value"].clone()));
            Ok("null".to_owned())
         },
         (Surface::PluginStore, "shared") => {
            let plugin = args["plugin"].as_str().ok_or(SurfaceError::Invalid)?;
            let key = args["key"].as_str().ok_or(SurfaceError::Invalid)?;
            let (enabled, value) = self
               .with(|state| {
                  state
                     .offered
                     .get(&(plugin.to_owned(), key.to_owned()))
                     .cloned()
               })
               .unwrap_or_default();
            Ok(serde_json::json!({ "enabled": enabled, "value": value }).to_string())
         },
         (Surface::PluginStore, "set-toolbox") => {
            self.with(|state| state.toolbox = args["items"].clone());
            Ok("null".to_owned())
         },
         (Surface::PluginStore, "themes") => {
            Ok(self.with(|state| state.themes.to_string()))
         },
         (Surface::PluginStore, "set-theme") => {
            self.with(|state| {
               for theme in state.themes.as_array_mut().into_iter().flatten() {
                  // One theme is on at a time, so turning one on turns off the rest.
                  if theme["name"] == args["name"] {
                     theme["enabled"] = args["enabled"].clone();
                  } else if args["enabled"] == true {
                     theme["enabled"] = false.into();
                  }
               }
            });
            Ok("null".to_owned())
         },
         (Surface::Profile, "refresh")
         | (Surface::SettingsPages, "open")
         | (Surface::Window, "panels-under-activity") => Ok("null".to_owned()),
         (Surface::Window, "selected-text") => {
            Ok(serde_json::json!(self.with(|state| state.selected.clone())).to_string())
         },
         (Surface::Window, "create-thread") => {
            let message = args["message"].as_str().and_then(|id| id.parse().ok());
            let message = message.ok_or(SurfaceError::Invalid)?;
            self.with(|state| state.threaded.push(message));
            Ok("null".to_owned())
         },
         (Surface::Window, "message-bounds") => {
            let message = args["message"].as_str().and_then(|id| id.parse::<u64>().ok());
            let message = message.ok_or(SurfaceError::Invalid)?;
            self
               .with(|state| state.bounds.get(&message).map(ToString::to_string))
               .ok_or(SurfaceError::Failed)
         },
         (Surface::Window, "reduced-motion") => Ok("false".to_owned()),
         (Surface::Window, "user-panel-width") => Ok("240.0".to_owned()),
         (Surface::Window, "theme") => {
            Ok(self.with(|state| serde_json::json!(state.theme).to_string()))
         },
         (Surface::Window, "set-theme") => {
            let theme = args["theme"].as_str().ok_or(SurfaceError::Invalid)?;
            if !["dark", "light", "darker", "midnight"].contains(&theme) {
               return Err(SurfaceError::Invalid);
            }
            self.with(|state| state.theme = Some(theme.to_owned()));
            Ok("null".to_owned())
         },
         (Surface::Window, "no-flash") => {
            self.with(|state| state.quiet_jumps += 1);
            Ok("null".to_owned())
         },
         // The tile with the hash 5 is of the tier "tier-5".
         (Surface::Profile, "show-badge-tier") => {
            Ok(args["tile"].as_str().map_or_else(
               || "null".to_owned(),
               |tile| serde_json::json!({ "key": format!("tier-{tile}") }).to_string(),
            ))
         },
         (Surface::Profile, "places") => {
            Ok(r#"["row","banner","actions","roles","name"]"#.to_owned())
         },
         (Surface::Profile, "popout") => {
            self.with(|state| state.popouts.push(args));
            Ok("null".to_owned())
         },
         (Surface::Profile, "picture") => {
            Ok(self.with(|state| {
               let gif = args["data"]
                  .as_str()
                  .is_some_and(|data| data.starts_with("R0lG"));
               let name = format!("{}{:032x}", if gif { "a_" } else { "" }, state.next());
               state.pictures.push((name.clone(), args));
               serde_json::json!({ "id": name }).to_string()
            }))
         },
         (Surface::Profile, "read-picture") => {
            Ok(self.with(|state| {
               let kept = state.pictures.iter().find(|(name, _)| args["id"] == **name);
               match kept {
                  Some((_, kept)) if kept["data"].is_string() => {
                     serde_json::json!({ "mime": "image/png", "data": kept["data"] }).to_string()
                  },
                  Some((_, kept)) => serde_json::json!({ "url": kept["url"] }).to_string(),
                  None => "null".to_owned(),
               }
            }))
         },
         (Surface::Profile, "forget-picture") => {
            self.with(|state| state.pictures.retain(|(name, _)| args["id"] != **name));
            Ok("null".to_owned())
         },
         (Surface::Decorations, "supports") => {
            let (host, no_boxes) = self.with(|state| (state.host, state.no_boxes));
            let mut parts = decoration_parts(host);
            parts.retain(|part| *part != "boxes" || !no_boxes);
            if parts.contains(&"boxes") {
               parts.push("file-cards");
            }
            if matches!(host, Host::Windows) {
               parts.push("forward-dialog");
            }
            serde_json::to_string(&parts).map_err(|_| SurfaceError::Failed)
         },
         (Surface::Decorations, "pin-menu") => {
            self.with(|state| state.pin_menu = args["rows"].clone());
            Ok("null".to_owned())
         },
         (Surface::Presence, "request-members") => {
            Ok(self.with(|state| {
               let nonce = format!("cindercord-{}", state.next());
               state.members.push((nonce.clone(), args));
               serde_json::json!({ "nonce": nonce }).to_string()
            }))
         },
         (Surface::Reactions, "set") => {
            let message = args["message"].as_str().ok_or(SurfaceError::Invalid)?;
            let reactions = args["reactions"].as_array().ok_or(SurfaceError::Invalid)?;
            self.with(|state| {
               for reaction in reactions {
                  let key = reaction["key"].as_str().ok_or(SurfaceError::Invalid)?;
                  let users = reaction["users"].as_array().ok_or(SurfaceError::Invalid)?;
                  let avatars = users
                     .iter()
                     .filter_map(|user| user["avatar"].as_str().map(str::to_owned))
                     .collect();
                  state
                     .reactors
                     .insert((message.to_owned(), key.to_owned()), avatars);
               }
               Ok("null".to_owned())
            })
         },
         (Surface::Reactions, "forget") => {
            self.with(|state| {
               match args["message"].as_str() {
                  Some(message) => state.reactors.retain(|(held, _), _| held != message),
                  None => state.reactors.clear(),
               }
            });
            Ok("null".to_owned())
         },
         (Surface::Presence, "set-voice-state") => {
            self.with(|state| state.voice_resends += 1);
            Ok("null".to_owned())
         },
         (Surface::Presence, "reconnect") => {
            self.with(|state| state.reconnects += 1);
            Ok("true".to_owned())
         },
         (Surface::Presence, "exit-idle") => {
            self.with(|state| state.idle_exits += 1);
            Ok("null".to_owned())
         },
         (Surface::Composer, "sending") => {
            Ok(phoenix_runtime::sending::now().unwrap_or_else(|| "null".to_owned()))
         },
         (Surface::Composer, "sending-files") => {
            let Some(names) = phoenix_runtime::sending::attachments() else {
               return Ok("null".to_owned());
            };
            self.with(|state| {
               if state.attached.is_empty() {
                  return Err(SurfaceError::NotFoundInThisBuild);
               }
               let files = names
                  .iter()
                  .enumerate()
                  .map(|(place, name)| {
                     // Files of one name go in the order they are attached.
                     let before = names[..place].iter().filter(|other| *other == name).count();
                     let same = state.attached.iter().enumerate().filter(|(_, (held, _))| held == name);
                     let at = same.map(|(at, _)| at).nth(before);
                     serde_json::json!({
                        "name": name,
                        "size": at.map(|at| state.attached[at].1.len()),
                        "file": at.map(|at| at.to_string()),
                     })
                  })
                  .collect::<Vec<_>>();
               Ok(serde_json::Value::from(files).to_string())
            })
         },
         (Surface::Composer, "read-file") => {
            let whole = |key: &str| {
               args[key]
                  .as_u64()
                  .and_then(|number| usize::try_from(number).ok())
                  .ok_or(SurfaceError::Invalid)
            };
            let (offset, length) = (whole("offset")?, whole("length")?);
            let file = args["file"].as_str().and_then(|file| file.parse::<usize>().ok());
            self.with(|state| {
               let (_, bytes) = file
                  .and_then(|file| state.attached.get(file))
                  .ok_or(SurfaceError::Invalid)?;
               let part = bytes.get(offset..).unwrap_or_default();
               let part = &part[..part.len().min(length)];
               Ok(serde_json::json!(BASE64_STANDARD.encode(part)).to_string())
            })
         },
         (Surface::Composer, "set-button-text") => {
            let text = args["text"].as_str().ok_or(SurfaceError::Invalid)?.to_owned();
            self.with(|state| state.beside = Some(text));
            Ok("null".to_owned())
         },
         (Surface::Composer, "uploads") => Ok(self.with(|state| state.uploads.clone())),
         (Surface::Composer, "get-draft") => Ok(self.with(|state| state.in_box.to_string())),
         (
            Surface::Composer,
            op @ ("set-draft"
            | "replace-range"
            | "insert"
            | "set-overlay"
            | "set-popup"
            | "set-strip"
            | "set-mark"
            | "set-pager"
            | "set-reply"
            | "hold-tooltip"
            | "set-upload-button"
            | "spell-learn"
            | "spell-unlearn"
            | "end-edit"
            | "set-hold-shortcut"),
         ) => {
            Ok(self.with(|state| {
               state.composer.push((op.to_owned(), args));
               "null".to_owned()
            }))
         },
         _ => Err(SurfaceError::NotFoundInThisBuild),
      }
   }

   fn takes_dropped_files(&self) -> Result<(), UiRefusal> {
      self.asked("takes_dropped_files".to_owned(), Host::windows_ui)
   }

   fn stage_files(&self, channel: u64, pasted: bool, paths: Vec<PathBuf>) -> Result<(), UiRefusal> {
      self.asked("stage_files".to_owned(), Host::windows_ui)?;
      self.with(|state| {
         if state.no_tray {
            return Err(UiRefusal::NotFoundInThisBuild);
         }
         state.staged.push((channel, pasted, paths));
         Ok(())
      })
   }

   fn draw_emoji(&self, emoji: &str, _side: u32) -> Result<EmojiPicture, String> {
      /// One white pixel.
      const PNG: [u8; 67] = [
         0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
         0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x3A,
         0x7E, 0x9B, 0x55, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x68,
         0x00, 0x00, 0x00, 0x82, 0x00, 0x81, 0x77, 0xCD, 0x72, 0xB6, 0x00, 0x00, 0x00, 0x00, 0x49,
         0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
      ];
      self
         .asked("draw_emoji".to_owned(), Host::desktop_ui)
         .map_err(|_| "not on this platform".to_owned())?;
      self.with(|state| state.emojis.push(emoji.to_owned()));
      Ok(EmojiPicture {
         png:      PNG.to_vec(),
         width:    1.25,
         baseline: 1.0,
      })
   }

   fn surface_listened(&self, listener: &SurfaceListener) -> Result<(), SurfaceError> {
      let SurfaceListener { area, kind, .. } = listener;
      // Every desktop has the list, whatever else of the window it hooks.
      if *area == Surface::Window && kind == "dm-list" {
         self.asked(format!("surface_listened {area:?} {kind}"), Host::desktop_ui)
            .map_err(SurfaceError::from)?;
         return self.with(|state| {
            if state.plain_dm_list {
               return Err(SurfaceError::NotFoundInThisBuild);
            }
            state.surfaces.push(listener.clone());
            Ok(())
         });
      }
      self.has_surface(format!("surface_listened {area:?} {kind}"), *area)?;
      match (area, kind.as_str()) {
         // The host refuses a pin that neither draws nor changes anything.
         (Surface::Decorations, "pin")
            if serde_json::from_str::<serde_json::Value>(&listener.options).is_ok_and(|pin| {
               let filled = pin["fill"] == true && !pin["background"].is_null();
               let empty = pin["icon"].as_array().is_none_or(Vec::is_empty) && pin["text"].is_null();
               let changes = pin["hide"] == true || pin["menu"] == true || !pin["paint"].is_null();
               empty && !filled && !changes
            }) =>
         {
            Err(SurfaceError::Invalid)
         },
         (Surface::Audio, "playback-ended" | "playback-error")
         | (Surface::Menus, "rows")
         | (Surface::Menus | Surface::Profile, "pressed")
         | (Surface::Profile, "badge-shown" | "buttons" | "overflow-rows" | "server-rows")
         | (Surface::Window, "click" | "channel-changed")
         | (Surface::Decorations, "pin" | "header-menu" | "box")
         | (
            Surface::Composer,
            "draft-changed" | "key" | "paste" | "autocomplete" | "time-mention" | "reply"
            | "button-context" | "upload-button" | "custom-status" | "hold" | "popup"
            | "gif-picker" | "spell-changed",
         )
         | (Surface::Notices, "pressed" | "closed")
         | (Surface::PluginStore, "shared-changed" | "toolbox-press")
         | (Surface::Presence, "identify" | "members-chunk" | "idle-return")
         | (Surface::Reactions, "drawn")
         | (
            Surface::SettingsPages,
            "header-button-pressed" | "own-opened" | "own-closed",
         ) => {
            self.with(|state| state.surfaces.push(listener.clone()));
            Ok(())
         },
         // Only the Windows client says what its Download button and its forward
         // dialog are about.
         (Surface::Menus, "download") | (Surface::Decorations, "forward-dialog") if self.with(|state| matches!(state.host, Host::Windows)) => {
            self.with(|state| state.surfaces.push(listener.clone()));
            Ok(())
         },
         // Its events come from [`crate::App::running_games`].
         (Surface::Games, "changed") => {
            self.with(|state| state.games.push(listener.id));
            Ok(())
         },
         _ => Err(SurfaceError::NotFoundInThisBuild),
      }
   }

   fn surface_unlistened(&self, listener: &SurfaceListener) {
      self.with(|state| {
         state.surfaces.retain(|held| held.id != listener.id);
         state.games.retain(|&id| id != listener.id);
         let pressed = |held: &SurfaceListener| {
            held.area == Surface::SettingsPages
               && held.kind == "header-button-pressed"
               && held.plugin == listener.plugin
         };
         if pressed(listener) && !state.surfaces.iter().any(pressed) {
            state.header.retain(|(plugin, _)| *plugin != listener.plugin);
         }
      });
   }

   /// Forgets what the settings page of a plugin that no longer runs was
   /// given, as the desktop client does.
   fn plugins_changed(&self) {
      let on = phoenix_runtime::plugins()
         .into_iter()
         .filter(|plugin| plugin.state.is_on())
         .map(|plugin| plugin.name)
         .collect::<Vec<_>>();
      self.with(|state| {
         state.fields.retain(|plugin, _| on.contains(plugin));
         state.header.retain(|(plugin, _)| on.contains(plugin));
      });
   }

   fn silence(&self, owner: &str) {
      self.with(|state| state.playing.retain(|(_, plugin, _)| plugin != owner));
   }

   fn stop_sound_preview(&self) {
      record("stop_sound_preview".to_owned());
   }

   fn take(&self, plugin: &str, tweak: Tweak) -> Result<Holding, UiRefusal> {
      self.asked(format!("take {plugin:?} {tweak:?}"), |host| {
         if host.desktop() {
            return tweak.check_desktop(host.names());
         }

         if matches!(host, Host::Ios) && tweak == Tweak::YoutubeEmbedAds {
            return Err(UiRefusal::NotOnThisPlatform);
         }
         MobileTweak::try_from(tweak).map(drop)
      })?;
      if self.with(|state| state.lacks == Some(tweak)) {
         return Err(UiRefusal::NotFoundInThisBuild);
      }

      let codecs = match tweak {
         Tweak::StreamCodecs(options) => {
            phoenix_runtime::codecs::ready();
            Some(phoenix_runtime::codecs::take(options)?)
         },
         Tweak::StreamCodecsOff(disabled) => {
            phoenix_runtime::codecs::ready();
            Some(phoenix_runtime::codecs::disable(disabled)?)
         },
         _ => None,
      };
      if let Some(holding) = codecs {
         self.keep(format!("{holding:?}"));
         return Ok(holding);
      }

      let held = self.with(|state| {
         let held = state.next();
         state.tweaks.push((held, tweak));
         held
      });
      let holding = Holding::Tweak(held);
      self.keep(format!("{holding:?}"));
      Ok(holding)
   }

   fn hide(&self, plugin: &str, id: &str) -> Result<Holding, UiRefusal> {
      record(format!("hide {plugin:?} {id:?}"));
      let held = self.with(|state| {
         let held = state.next();
         state.hidden.push((held, id.to_owned()));
         held
      });
      let holding = Holding::Hidden(held);
      self.keep(format!("{holding:?}"));
      Ok(holding)
   }

   fn host(&self) -> (&'static str, &'static str) {
      self.with(|state| state.host.names())
   }
}
