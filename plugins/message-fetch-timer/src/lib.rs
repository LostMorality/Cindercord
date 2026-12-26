//! Port of Equicord's MessageFetchTimer by GroupXyz.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/messageFetchTimer

mod color;

use std::{
   cell::RefCell,
   collections::HashMap,
};

use exports::sunbird::plugin::discord_write_handler::RequestVerdict;
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
      observe,
   },
   discord_write::intercept_requests,
   entities::Body,
   host::{
      defer,
      now,
      sleep,
   },
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Icon,
   ui::{
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      UiError,
      current_place,
      mount,
   },
};
use sunbird_sdk::{
   Api,
   ComposerOp,
   Slot,
   Surface,
   WindowKind,
};

const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24"><path d="M12,2A10,10 0 0,0 2,12A10,10 0 0,0 12,22A10,10 0 0,0 22,12A10,10 0 0,0 12,2M12,4A8,8 0 0,1 20,12A8,8 0 0,1 12,20A8,8 0 0,1 4,12A8,8 0 0,1 12,4M12.5,7V12.25L17,14.92L16.25,16.15L11,13V7H12.5Z"/></svg>"#;
/// How often the open channel is checked where the host doesn't tell when it
/// changes, and how often the tooltip's age is where it does.
const PLACE_POLL_MS: u32 = 250;
const AGE_POLL_MS: u32 = 5000;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "showIcon",
      title = "Show Icon",
      description = "Show fetch time icon in message bar",
      default = true
   )]
   show_icon:  bool,
   #[setting(
      key = "showMs",
      title = "Show Ms",
      description = "Show milliseconds in timing",
      default = true
   )]
   show_ms:    bool,
   #[setting(
      key = "iconColor",
      title = "Icon Color",
      description = "Icon color (CSS color value)",
      default = "#00d166"
   )]
   icon_color: String,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Watch,
   Button,
   Time,
   Asked,
   Loaded,
}

/// What the message bar shows.
#[derive(Clone, PartialEq, Eq)]
struct Shown {
   tooltip: String,
   time:    String,
   color:   Option<u32>,
}

struct Drawn {
   shown: Shown,
   icon:  (Mounted, Node),
   /// A second button with the time, where a button can't have it beside its
   /// icon.
   time:  Option<(Mounted, Node)>,
}

#[derive(Clone, Copy)]
struct Timing {
   took: u64,
   at:   u64,
}

#[derive(Default)]
struct State {
   open:    Option<u64>,
   /// When each channel being opened started to load.
   started: HashMap<u64, u64>,
   timings: HashMap<u64, Timing>,
   drawn:   Option<Drawn>,
   /// The channel whose time couldn't be drawn, which is not tried again.
   failed:  Option<u64>,
   _hooks:  Vec<Interceptor>,
   changes: Option<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn time_ago(ms: u64) -> String {
   let minutes = ms / 60_000;
   let hours = minutes / 60;
   let days = hours / 24;
   let (count, unit) = if days > 0 {
      (days, "day")
   } else if hours > 0 {
      (hours, "hour")
   } else if minutes > 0 {
      (minutes, "minute")
   } else {
      return "just now".to_owned();
   };
   format!("{count} {unit}{} ago", if count > 1 { "s" } else { "" })
}

/// What belongs in the message bar for a channel that loaded in `timing`.
fn shown(timing: Timing, options: &Options) -> Option<Shown> {
   let seconds = (timing.took + 500) / 1000;
   if !options.show_icon || (!options.show_ms && seconds == 0) {
      return None;
   }
   Some(Shown {
      tooltip: format!(
         "Messages loaded in {}ms ({})",
         timing.took,
         time_ago(now().saturating_sub(timing.at))
      ),
      time:    if options.show_ms {
         format!("{}ms", timing.took)
      } else {
         format!("{seconds}s")
      },
      color:   color::parse(&options.icon_color),
   })
}

fn icon(shown: &Shown) -> Component {
   Component::Button(Button {
      label:    shown.tooltip.clone(),
      icon:     Some(Icon::Svg(ICON.to_owned())),
      style:    ButtonStyle::Icon,
      active:   false,
      disabled: false,
   })
}

/// Puts the time beside the icon, or says a button can't have it there.
fn beside(shown: &Shown) -> bool {
   let args = format!(
      r#"{{"tag":{},"text":"{}","color":{}}}"#,
      u32::from(Hook::Button),
      shown.time,
      shown
         .color
         .map_or_else(|| "null".to_owned(), |color| color.to_string())
   );
   call(
      Surface::Composer.name(),
      ComposerOp::SetButtonText.name(),
      &args,
   )
   .is_ok()
}

fn time(shown: &Shown) -> Component {
   Component::Button(Button {
      label:    shown.time.clone(),
      icon:     None,
      style:    ButtonStyle::Ghost,
      active:   shown.color.is_some(),
      disabled: false,
   })
}

impl Drawn {
   fn new(shown: Shown) -> Result<Self, UiError> {
      let slot = Slot::ComposerActions.name();
      let clock = Node::create(Hook::Button.into(), &icon(&shown))?;
      let icon = (mount(slot, &clock)?, clock);
      let time = if beside(&shown) {
         None
      } else {
         let text = Node::create(Hook::Time.into(), &time(&shown))?;
         text.set_active_color(shown.color)?;
         Some((mount(slot, &text)?, text))
      };
      Ok(Self { shown, icon, time })
   }

   fn update(&mut self, shown: Shown) -> Result<(), UiError> {
      if self.shown == shown {
         return Ok(());
      }
      self.icon.1.update(&icon(&shown))?;
      if (&self.shown.time, self.shown.color) != (&shown.time, shown.color) {
         if let Some((_, text)) = &self.time {
            text.set_active_color(shown.color)?;
            text.update(&time(&shown))?;
         } else {
            beside(&shown);
         }
      }
      self.shown = shown;
      Ok(())
   }
}

/// Puts the open channel's time in the message bar, or takes it out.
fn draw(state: &mut State) {
   if state.failed.is_some() && state.failed == state.open {
      return;
   }
   state.failed = None;
   let wanted = state
      .open
      .and_then(|open| state.timings.get(&open))
      .and_then(|&timing| shown(timing, &Options::load()));
   let done = match (wanted, &mut state.drawn) {
      (None, drawn) => {
         *drawn = None;
         Ok(())
      },
      (Some(shown), Some(drawn)) => drawn.update(shown),
      (Some(shown), None) => Drawn::new(shown).map(|drawn| state.drawn = Some(drawn)),
   };
   if let Err(err) = done {
      state.drawn = None;
      state.failed = state.open;
      write(Level::Warn, &format!("message bar: {}", err.name()));
   }
}

/// Takes the channel on screen as the open one.
fn follow(state: &mut State) {
   let Some(open) = current_place().channel else {
      return;
   };
   if state.open.replace(open) != Some(open) {
      let start = state.started.remove(&open).unwrap_or_else(now);
      state.started.clear();
      state.started.insert(open, start);
   }
}

/// The channel whose newest messages, or those around one, `request` reads.
fn opening(request: &Request) -> Option<u64> {
   let older = request
      .query
      .iter()
      .any(|(key, _)| key == "before" || key == "after");
   request.channel.filter(|_| !older)
}

struct MessageFetchTimer;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   tags: Hook,
   grants: [discord_write, surfaces],
   description: "Shows how long it took to fetch messages for the current channel",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "GroupXyz",
)]
impl Plugin for MessageFetchTimer {
   async fn init() -> Result<(), String> {
      let route = || {
         Route {
            method:   Some(Method::Get),
            endpoint: Api::Messages.into(),
         }
      };
      STATE.with_borrow_mut(|state| {
         state.open = current_place().channel;
         state.changes = listen(
            Hook::Watch.into(),
            Surface::Window.name(),
            WindowKind::ChannelChanged.name(),
            "null",
         )
         .ok();
         state._hooks = vec![
            intercept_requests(Hook::Asked.into(), &route()),
            observe(Hook::Loaded.into(), &route()),
         ];
      });
      defer(Hook::Watch.into(), 0);
      Ok(())
   }

   async fn deferred(_tag: Hook, _id: u64) {
      loop {
         let told = STATE.with_borrow_mut(|state| {
            follow(state);
            draw(state);
            state.changes.is_some()
         });
         sleep(if told { AGE_POLL_MS } else { PLACE_POLL_MS }).await;
      }
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, _payload: String) {
      STATE.with_borrow_mut(|state| {
         follow(state);
         draw(state);
      });
   }

   fn discord_request(_tag: Hook, request: Request, _body: &Body) -> RequestVerdict {
      if let Some(channel) = opening(&request) {
         STATE.with_borrow_mut(|state| {
            if state.open != Some(channel) {
               state.started.insert(channel, now());
            }
         });
      }
      RequestVerdict::Keep
   }

   async fn discord_response(_tag: Hook, request: Request, status: u16, _body: &Body) {
      let Some(channel) = opening(&request).filter(|_| (200..300).contains(&status)) else {
         return;
      };
      let at = now();
      STATE.with_borrow_mut(|state| {
         follow(state);
         let Some(start) = state.started.remove(&channel) else {
            return;
         };
         // Discord also reads channels ahead of opening them.
         if state.open == Some(channel) {
            state.timings.entry(channel).or_insert(Timing {
               took: at.saturating_sub(start),
               at,
            });
            draw(state);
         }
      });
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      STATE.with_borrow_mut(draw);
   }
}
