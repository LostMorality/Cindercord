//! Smokescreen: others see you muted, deafened or on camera while you still
//! hear and speak. The idea is hyyven's FakeDeafen.
//!
//! The voice state frames (op 4) the client sends are rewritten on their way
//! out, and turning a fake on or off asks the `presence` surface to have the
//! last one sent again. Hosts that can't apply the change with the next voice
//! state Discord sends itself (joining, muting, deafening).
//!
//! The plugin keeps the id `fake-deafen`, which installs, updates, the on
//! switch and saved settings go by. `shown_name` in the runtime titles it.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::HashSet,
};

use exports::sunbird::plugin::{
   gateway_send_handler::Verdict as FrameVerdict,
   ui_handler::Event as Pressed,
};
use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   gateway_send::{
      SendHook,
      intercept,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Kind,
      Spec,
      SwitchSpec,
   },
   storage,
   stores::{
      Cell as Field,
      sql,
   },
   surfaces::call,
   types::{
      Icon,
      Place,
   },
   ui::{
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      Shortcut,
      UiError,
      add_shortcut,
      mount,
      toast,
   },
};
use sunbird_sdk::{
   Event,
   PresenceOp,
   Slot,
   Surface,
};

/// The gateway's voice state update.
const VOICE_STATE_OP: u32 = 4;
/// Discord's channel type for a stage.
const STAGE: u64 = 13;
const RED: &str = "#ed4245";
/// Where the fakes the shortcut turns back on are stored.
const LAST_USED: &str = "lastUsed";
/// Marks the settings of FakeDeafen as taken over.
const MOVED: &str = "moved";
/// FakeDeafen's settings, with the ones that do the same now.
const OLD: [(&str, &str); 3] = [
   ("showMuteButton", "showMute"),
   ("showButton", "showDeafen"),
   ("enableKeybind", "keybind"),
];

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Mute,
   Deafen,
   Camera,
   Keys,
   Frame,
   Channels,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fake {
   Mute,
   Deafen,
   Camera,
}

impl Fake {
   /// In the order of their buttons.
   const ALL: [Self; 3] = [Self::Mute, Self::Deafen, Self::Camera];

   const fn name(self) -> &'static str {
      match self {
         Self::Mute => "mute",
         Self::Deafen => "deafen",
         Self::Camera => "camera",
      }
   }

   const fn title(self) -> &'static str {
      match self {
         Self::Mute => "Fake Mute",
         Self::Deafen => "Fake Deafen",
         Self::Camera => "Fake Camera",
      }
   }

   const fn hook(self) -> Hook {
      match self {
         Self::Mute => Hook::Mute,
         Self::Deafen => Hook::Deafen,
         Self::Camera => Hook::Camera,
      }
   }

   /// Its field in a voice state update.
   const fn field(self) -> &'static str {
      match self {
         Self::Mute => "self_mute",
         Self::Deafen => "self_deaf",
         Self::Camera => "self_video",
      }
   }

   const fn shown(self, options: &Options) -> bool {
      match self {
         Self::Mute => options.show_mute,
         Self::Deafen => options.show_deafen,
         Self::Camera => options.show_camera,
      }
   }

   /// Discord's own glyph for the real thing.
   const fn glyph(self) -> &'static str {
      match self {
         Self::Mute => {
            "M12 2a4 4 0 0 0-4 4v4a4 4 0 0 0 8 0V6a4 4 0 0 0-4-4ZM6 10a1 1 0 0 0-2 0 8 8 0 0 0 7 \
             7.940V20H9a1 1 0 1 0 0 2h6a1 1 0 1 0 0-2h-2v-2.060A8 8 0 0 0 20 10a1 1 0 1 0-2 0 6 6 \
             0 0 1-12 0Z"
         },
         Self::Deafen => {
            "M12 3a9 9 0 0 0-8.95 10h1.87a5 5 0 0 1 4.1 2.13l1.37 1.97a3.1 3.1 0 0 1-.17 3.78 2.85 \
             2.85 0 0 1-3.55.74 11 11 0 1 1 10.66 0c-1.27.71-2.73.23-3.55-.74a3.1 3.1 0 0 \
             1-.17-3.78l1.38-1.97a5 5 0 0 1 4.1-2.13h1.86A9 9 0 0 0 12 3Z"
         },
         Self::Camera => {
            "M4 4a3 3 0 0 0-3 3v10a3 3 0 0 0 3 3h11a3 3 0 0 0 3-3v-2.12a1 1 0 0 0 .55.9l3 1.5a1 1 \
             0 0 0 1.45-.9V7.62a1 1 0 0 0-1.45-.9l-3 1.5a1 1 0 0 0-.55.9V7a3 3 0 0 0-3-3H4Z"
         },
      }
   }

   fn button(self) -> Component {
      let on = ACTIVE.get()[self as usize];
      let color = if on { RED } else { "currentColor" };
      let glyph = self.glyph();
      let (badge, outline) = Options::load().icon_style.badge();
      Component::Button(Button {
         label:    format!(
            "{} {}",
            if on { "Turn Off" } else { "Turn On" },
            self.title()
         ),
         icon:     Some(Icon::Svg(format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24" fill="{color}"><mask id="cut" maskUnits="userSpaceOnUse" x="0" y="0" width="24" height="24"><rect width="24" height="24" fill="white"/><path d="{outline}" fill="black" stroke="black" stroke-width="3.2" stroke-linejoin="round"/></mask><path d="{glyph}" mask="url(#cut)"/><path d="{badge}" fill-rule="evenodd"/></svg>"#
         ))),
         style:    if on {
            ButtonStyle::Danger
         } else {
            ButtonStyle::Icon
         },
         active:   on,
         disabled: false,
      })
   }
}

/// What tells the fake buttons apart from the real ones.
#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum IconStyle {
   #[choice(value = "ghost", label = "Ghost")]
   Ghost,
   #[choice(value = "mask", label = "Mask")]
   Mask,
}

impl IconStyle {
   /// The badge, and the outline to cut out of the glyph behind it.
   const fn badge(self) -> (&'static str, &'static str) {
      match self {
         Self::Ghost => {
            (
               "M12.500 23.200V17.300a5 5 0 0 1 10 0v5.900l-1.700-1.300-1.650 \
                1.300-1.650-1.300-1.650 1.300-1.650-1.300ZM15.700 16.400a1.050 1.300 0 1 0 0 \
                2.600 1.050 1.300 0 0 0 0-2.600Zm3.600 0a1.050 1.300 0 1 0 0 2.600 1.050 1.300 0 \
                0 0 0-2.600Z",
               "M12.500 23.200V17.300a5 5 0 0 1 10 0v5.900l-1.700-1.300-1.650 \
                1.300-1.650-1.300-1.650 1.300-1.650-1.300Z",
            )
         },
         Self::Mask => {
            (
               "M12 14.300c3.500 1.100 7.500 1.100 11 0v3.500c0 3-2.200 5-5.500 \
                5.600-3.300-.600-5.500-2.600-5.500-5.600ZM13.700 17.600c.700 1 2.200 1.100 \
                2.900.200-.600-1-2.100-1.200-2.900-.200Zm4.700.200c.700.900 2.200.800 \
                2.900-.200-.800-1-2.300-.800-2.900.200Z",
               "M12 14.300c3.500 1.100 7.500 1.100 11 0v3.500c0 3-2.200 5-5.500 \
                5.600-3.300-.600-5.500-2.600-5.500-5.600Z",
            )
         },
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "iconStyle",
      title = "Icon Style",
      description = "The mark that tells the fake buttons apart from the real ones",
      default = IconStyle::Ghost
   )]
   icon_style:  IconStyle,
   #[setting(
      key = "showMute",
      title = "Show Fake Mute",
      description = "Show the Fake Mute button",
      default = true
   )]
   show_mute:   bool,
   #[setting(
      key = "showDeafen",
      title = "Show Fake Deafen",
      description = "Show the Fake Deafen button",
      default = true
   )]
   show_deafen: bool,
   #[setting(
      key = "showCamera",
      title = "Show Fake Camera",
      description = "Show the Fake Camera button",
      default = true
   )]
   show_camera: bool,
   #[setting(
      key = "keybind",
      title = "Ctrl+Shift+Q",
      description = "Turns off everything you're faking, and turns the same ones back on when \
                     pressed again. Works while Discord is focused.",
      default = true
   )]
   keybind:     bool,
}

#[derive(Default)]
struct State {
   frames:   Option<SendHook>,
   channels: Vec<Subscription>,
   buttons:  [Option<(Node, Mounted)>; 3],
   keys:     Option<Mounted>,
   /// The stage channels known so far, since a frame has to be answered at
   /// once.
   stages:   HashSet<u64>,
   /// Whether they were read at all. Until then any channel may be one.
   read:     bool,
}

thread_local! {
   /// Which of [`Fake::ALL`] are on.
   static ACTIVE: Cell<[bool; 3]> = const { Cell::new([false; 3]) };
   /// Whether the user was told once that the host can't resend the voice
   /// state.
   static WARNED: Cell<bool> = const { Cell::new(false) };
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Carries FakeDeafen's settings over, once.
fn move_old() {
   if storage::get(MOVED).is_some() {
      return;
   }
   // Only settings on the page can be read.
   settings::define(&OLD.map(|(key, _)| {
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
   let off = OLD.map(|(key, _)| matches!(settings::get(key), settings::Value::Switch(false)));
   Options::define();
   let kept = OLD
      .iter()
      .zip(off)
      .filter(|(_, off)| *off)
      .all(|((_, key), _)| settings::set(key, &settings::Value::Switch(false)));
   if kept && let Err(err) = storage::set(MOVED, "true") {
      write(Level::Warn, &format!("old settings: {}", err.name()));
   }
}

/// Mounts `fake`'s button in the account row, or logs why it can't.
fn place(fake: Fake) -> Option<(Node, Mounted)> {
   let mounted = Node::create(fake.hook().into(), &fake.button())
      .and_then(|node| mount(Slot::AccountActions.name(), &node).map(|mounted| (node, mounted)));
   mounted
      .inspect_err(|err| {
         write(Level::Warn, &format!("no account button: {}", err.name()));
      })
      .ok()
}

fn shortcut() -> Option<Mounted> {
   let shortcut = Shortcut {
      key:   "Q".to_owned(),
      ctrl:  true,
      shift: true,
      alt:   false,
   };
   add_shortcut(Hook::Keys.into(), &shortcut)
      .inspect_err(|err| {
         write(Level::Warn, &format!("no ctrl+shift+Q: {}", err.name()));
      })
      .ok()
}

/// Puts the buttons and the shortcut the settings ask for in place, and takes
/// away the rest.
fn sync() {
   let options = Options::load();
   STATE.with_borrow_mut(|state| {
      let wanted = Fake::ALL.map(|fake| fake.shown(&options));
      if state.buttons.each_ref().map(Option::is_some) != wanted {
         // They stand in the order they were mounted.
         state.buttons = Default::default();
         state.buttons = Fake::ALL.map(|fake| fake.shown(&options).then(|| place(fake)).flatten());
      }
      if !options.keybind {
         state.keys = None;
      } else if state.keys.is_none() {
         state.keys = shortcut();
      }
   });
}

fn redraw() {
   STATE.with_borrow(|state| {
      for (fake, button) in Fake::ALL.into_iter().zip(&state.buttons) {
         if let Some((node, _)) = button {
            let _ = node.update(&fake.button());
         }
      }
   });
}

/// Has the voice state sent again so the change shows to others now. The frame
/// hook puts the fakes into it on the way out.
fn resend() -> Result<(), UiError> {
   call(
      Surface::Presence.name(),
      PresenceOp::SetVoiceState.name(),
      "{}",
   )
   .map(drop)
}

/// Fakes `next` and nothing else.
async fn apply(next: [bool; 3]) {
   ACTIVE.set(next);
   redraw();
   if next != [false; 3] {
      learn_stages().await;
      if ACTIVE.get() != next {
         return;
      }
      let deafen_only = [false, next[Fake::Deafen as usize], false];
      if next != deafen_only && !STATE.with_borrow(|state| state.read) {
         ACTIVE.set(deafen_only);
         redraw();
         write(
            Level::Warn,
            "the channels are not loaded, so mute and camera are off",
         );
         toast("Smokescreen: only Fake Deafen works until Discord has loaded your channels");
      }
   }
   if let Err(err) = resend() {
      write(
         Level::Info,
         &format!("resending voice state: {}", err.name()),
      );
      if !WARNED.replace(true) {
         toast("Smokescreen: shows to others the next time your voice state changes");
      }
   }
}

async fn toggle(fake: Fake) {
   let mut next = ACTIVE.get();
   next[fake as usize] ^= true;
   if next != [false; 3] {
      let names = Fake::ALL
         .into_iter()
         .filter(|fake| next[*fake as usize])
         .map(|fake| format!("\"{}\"", fake.name()))
         .collect::<Vec<_>>();
      if let Err(err) = storage::set(LAST_USED, &format!("[{}]", names.join(","))) {
         write(
            Level::Warn,
            &format!("saving the last used: {}", err.name()),
         );
      }
   }
   apply(next).await;
}

/// Turns everything faked off, or the last used fakes back on.
async fn toggle_all() {
   if ACTIVE.get() != [false; 3] {
      return apply([false; 3]).await;
   }
   let names = storage::get(LAST_USED)
      .and_then(|stored| Value::parse(&stored))
      .map_or_else(Vec::new, |stored| {
         stored
            .items()
            .iter()
            .filter_map(Value::text)
            .collect::<Vec<_>>()
      });
   let last = Fake::ALL.map(|fake| names.iter().any(|name| name == fake.name()));
   apply(if last == [false; 3] {
      [true, true, false]
   } else {
      last
   })
   .await;
}

/// Reads which channels are stages from the client's cache.
async fn learn_stages() {
   let query = format!(
      "SELECT json_extract(CAST(v AS TEXT), '$.id') FROM channels WHERE json_extract(CAST(v AS \
       TEXT), '$.type') = {STAGE}"
   );
   match sql(query, Vec::new()).await {
      Ok(found) => {
         let ids = found.rows.iter().filter_map(|row| {
            match row.first() {
               Some(Field::Text(id)) => id.parse::<u64>().ok(),
               _ => None,
            }
         });
         STATE.with_borrow_mut(|state| {
            state.stages.extend(ids);
            state.read = true;
         });
      },
      Err(err) => write(Level::Warn, &format!("reading the stages: {err}")),
   }
}

/// Follows a channel made or changed since.
fn note_channel(channel: &Value) {
   let number = |key| channel.get(key).and_then(|value| value.unsigned());
   let (Some(id), Some(kind)) = (number("id"), number("type")) else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      if kind == STAGE {
         state.stages.insert(id);
      } else {
         state.stages.remove(&id);
      }
   });
}

/// `data`, a voice state update's `d`, with the fakes in it, or None to send
/// it as is.
fn faked(data: &str) -> Option<String> {
   let active = ACTIVE.get();
   if active == [false; 3] {
      return None;
   }
   let value = Value::parse(data)?;
   let channel = value.get("channel_id")?.unsigned()?;
   // On a stage a camera needs stream details a fake one doesn't have, and a
   // stage whose only speaker looks muted starts playing its waiting music.
   let stage = STATE.with_borrow(|state| !state.read || state.stages.contains(&channel));
   let mut changed = false;
   for fake in Fake::ALL {
      let real = value.get(fake.field()).and_then(|on| on.boolean());
      if active[fake as usize] && real != Some(true) && (!stage || fake == Fake::Deafen) {
         changed |= value.set(fake.field(), "true");
      }
   }
   changed.then(|| value.to_text())
}

struct Smokescreen;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, gateway_send, surfaces],
   description: "Look muted, deafened or on camera to everyone else while you still hear and talk. Adds Fake Mute, Fake Deafen and Fake Camera buttons next to your real Mute and Deafen, each on its own.",
   version: "1.1.0",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for Smokescreen {
   async fn init() -> Result<(), String> {
      move_old();
      let frames = intercept(Hook::Frame.into(), VOICE_STATE_OP)
         .map_err(|err| format!("can't rewrite voice state frames: {err:?}"))?;
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let channels = [
         Event::ChannelCreate,
         Event::ChannelUpdate,
         Event::GuildCreate,
      ]
      .into_iter()
      .filter_map(|event| {
         subscribe(Hook::Channels.into(), event.name(), all)
            .inspect_err(|err| {
               write(Level::Warn, &format!("no {}: {}", event.name(), err.name()));
            })
            .ok()
      })
      .collect();
      STATE.with_borrow_mut(|state| {
         state.frames = Some(frames);
         state.channels = channels;
      });
      sync();
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, _options: Options) {
      if key == OptionsKey::IconStyle {
         redraw();
      } else {
         sync();
      }
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let json = payload.json();
      if payload.event() == Event::GuildCreate.name() {
         for channel in json
            .get("channels")
            .map_or_else(Vec::new, |list| list.items())
         {
            note_channel(&channel);
         }
      } else {
         note_channel(&json);
      }
   }

   fn gateway_send(tag: Hook, op: u32, data: String) -> FrameVerdict {
      if tag != Hook::Frame || op != VOICE_STATE_OP {
         return FrameVerdict::Keep;
      }
      faked(&data).map_or(FrameVerdict::Keep, FrameVerdict::Replace)
   }

   async fn ui_event(tag: Hook, event: Pressed, _place: Place) {
      if !matches!(event, Pressed::Press) {
         return;
      }
      match tag {
         Hook::Mute => toggle(Fake::Mute).await,
         Hook::Deafen => toggle(Fake::Deafen).await,
         Hook::Camera => toggle(Fake::Camera).await,
         Hook::Keys => toggle_all().await,
         Hook::Frame | Hook::Channels => {},
      }
   }

   async fn account_switched(_user: u64) {
      STATE.with_borrow_mut(|state| {
         state.stages.clear();
         state.read = false;
      });
      if ACTIVE.get() != [false; 3] {
         apply([false; 3]).await;
      }
   }

   // Not `stopping`, which reloads and updates skip.
   fn leaving() {
      if ACTIVE.replace([false; 3]) != [false; 3] {
         let _ = resend();
      }
   }
}
