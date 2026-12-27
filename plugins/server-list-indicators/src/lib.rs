//! Port of Vencord's ServerListIndicators by Rini. The counts are drawn in a
//! tile like a server's, each beside its icon and written out in the tooltip.
//! Hosts without such tiles get a plain button with the same words.

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      online_friends,
      subscribe,
   },
   host::{
      defer,
      sleep,
   },
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      mount,
   },
};
use sunbird_sdk::{
   Event as Gateway,
   MenusKind,
   MenusOp,
   Slot,
   Surface,
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Button,
   Presence,
   Servers,
   Tile,
}

#[derive(Clone, Copy, sunbird_sdk::Choice)]
enum Mode {
   #[choice(value = "friends", label = "Only online friend count")]
   Friends,
   #[choice(value = "servers", label = "Only server count")]
   Servers,
   #[choice(value = "both", label = "Both server and online friend counts")]
   Both,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(key = "mode", title = "Mode", default = Mode::Friends)]
   mode: Mode,
}

/// The tile's id.
const TILE: &str = "indicators";

/// The original's FriendsIcon and ServerIcon, 24 by 24.
const FRIENDS_ICON: [&str; 2] = [
   "M13 10a4 4 0 1 0 0-8 4 4 0 0 0 0 8Z",
   "M3 5v-.75C3 3.56 3.56 3 4.25 3s1.24.56 1.33 1.25C6.12 8.65 9.46 12 13 12h1a8 8 0 0 1 8 8 2 2 \
    0 0 1-2 2 .21.21 0 0 1-.2-.15 7.65 7.65 0 0 0-1.32-2.3c-.15-.2-.42-.06-.39.17l.25 \
    2c.02.15-.1.28-.25.28H9a2 2 0 0 1-2-2v-2.22c0-1.57-.67-3.05-1.53-4.37A15.85 15.85 0 0 1 3 5Z",
];
const SERVER_ICON: [&str; 2] = [
   "M10.55 4.4c.13-.24.1-.54-.12-.71L8.6 2.24a1 1 0 0 0-1.24 0l-4 3.15a1 1 0 0 0-.38.79v4.03c0 \
    .43.5.66.82.39l2.28-1.9a3 3 0 0 1 3.84 0c.03.02.08 0 .08-.04V6.42a4 4 0 0 1 .55-2.02ZM7.36 \
    10.23a1 1 0 0 1 1.28 0l1.18.99 2.98 2.48 1.84 1.53a1 1 0 0 1-.67 1.77.1.1 0 0 0-.1.09l-.23 \
    3.06a2 2 0 0 1-2 1.85H4.36a2 2 0 0 1-2-1.85l-.24-3.16a1 1 0 0 1-.76-1.76l6-5Z",
   "M12 10.2c0 .14.07.28.18.38l3.74 3.12a3 3 0 0 1 .03 4.58.55.55 0 0 0-.2.37l-.12 1.65a4 4 0 0 \
    1-.17.9c-.12.38.13.8.52.8H20a2 2 0 0 0 2-2V3.61a1.5 1.5 0 0 0-2-1.41l-6.66 2.33A2 2 0 0 0 12 \
    6.42",
];

/// The digits of Noto Sans (SIL Open Font License) at 12 pixels from their
/// baseline, as a tile draws only shapes.
const DIGITS: [&str; 10] = [
   "M6.29 -4.31Q6.29 -2.15 5.61 -1.01Q4.93 0.12 3.46 0.12Q2.06 0.12 1.34 -1Q0.62 -2.11 0.62 \
    -4.31Q0.62 -5.6 0.89 -6.59Q1.16 -7.58 1.79 -8.14Q2.41 -8.7 3.47 -8.7Q4.5 -8.7 5.12 -8.15Q5.74 \
    -7.61 6.01 -6.62Q6.29 -5.63 6.29 -4.31ZM1.69 -4.31Q1.69 -2.51 2.12 -1.63Q2.54 -0.76 3.46 \
    -0.76Q4.4 -0.76 4.81 -1.64Q5.22 -2.52 5.22 -4.31Q5.22 -5.39 5.07 -6.17Q4.92 -6.96 4.54 \
    -7.39Q4.16 -7.81 3.47 -7.81Q2.78 -7.81 2.39 -7.37Q2 -6.94 1.85 -6.15Q1.69 -5.36 1.69 -4.31Z",
   "M4.48 0H3.4V-5.81Q3.4 -6.19 3.4 -6.64Q3.4 -7.08 3.42 -7.4Q3.26 -7.26 3.13 -7.14Q3 -7.02 2.81 \
    -6.88L1.52 -5.89L0.95 -6.6L3.52 -8.57H4.48Z",
   "M6.14 0H0.58V-0.74L3.04 -3.31Q3.65 -3.95 4.03 -4.42Q4.42 -4.9 4.6 -5.33Q4.78 -5.77 4.78 \
    -6.3Q4.78 -7.01 4.36 -7.39Q3.94 -7.78 3.24 -7.78Q2.28 -7.78 1.28 -6.95L0.7 -7.66Q1.26 -8.14 \
    1.9 -8.41Q2.54 -8.69 3.35 -8.69Q4.09 -8.69 4.66 -8.4Q5.22 -8.11 5.53 -7.6Q5.84 -7.09 5.84 \
    -6.42Q5.84 -5.7 5.6 -5.12Q5.35 -4.55 4.89 -4Q4.43 -3.46 3.76 -2.8L1.97 -0.94V-0.9H6.14Z",
   "M5.88 -6.65Q5.88 -5.77 5.35 -5.22Q4.81 -4.67 4.03 -4.5V-4.48Q5.04 -4.34 5.59 -3.83Q6.14 -3.31 \
    6.14 -2.38Q6.14 -1.67 5.79 -1.1Q5.44 -0.54 4.73 -0.21Q4.03 0.12 2.96 0.12Q2.21 0.12 1.6 \
    -0.02Q1 -0.16 0.5 -0.37V-1.3Q1 -1.06 1.62 -0.91Q2.24 -0.76 2.84 -0.76Q3.96 -0.76 4.49 \
    -1.21Q5.03 -1.67 5.03 -2.42Q5.03 -3.26 4.42 -3.64Q3.8 -4.01 2.64 -4.01H1.82V-4.85H2.65Q3.61 \
    -4.85 4.22 -5.24Q4.84 -5.64 4.84 -6.44Q4.84 -7.13 4.39 -7.46Q3.94 -7.8 3.2 -7.8Q2.57 -7.8 \
    2.02 -7.59Q1.48 -7.38 1.03 -7.07L0.58 -7.81Q1.1 -8.2 1.76 -8.44Q2.42 -8.69 3.34 -8.69Q4.49 \
    -8.69 5.18 -8.15Q5.88 -7.62 5.88 -6.65Z",
   "M6.77 -2.08H5.41V0H4.36V-2.08H0.26V-2.86L4.4 -8.6H5.41V-2.92H6.77ZM4.36 -5.57Q4.36 -6.16 4.37 \
    -6.56Q4.38 -6.97 4.38 -7.26H4.34Q4.18 -6.96 4.05 -6.76Q3.92 -6.56 3.7 -6.24L1.28 -2.92H4.36Z",
   "M3.52 -5.3Q4.72 -5.3 5.47 -4.63Q6.22 -3.95 6.22 -2.7Q6.22 -1.37 5.37 -0.62Q4.52 0.12 3.02 \
    0.12Q2.32 0.12 1.75 -0.01Q1.18 -0.14 0.77 -0.37V-1.31Q1.19 -1.08 1.76 -0.92Q2.34 -0.76 2.95 \
    -0.76Q3.96 -0.76 4.55 -1.26Q5.14 -1.76 5.14 -2.68Q5.14 -3.49 4.61 -3.97Q4.09 -4.44 3.07 \
    -4.44Q2.6 -4.44 2.21 -4.37Q1.82 -4.3 1.46 -4.2L1 -4.46L1.34 -8.57H5.68V-7.66H2.26L2.03 \
    -5.11Q2.28 -5.17 2.63 -5.24Q2.98 -5.3 3.52 -5.3Z",
   "M0.66 -3.64Q0.66 -6.04 1.61 -7.37Q2.56 -8.7 4.58 -8.7Q4.91 -8.7 5.23 -8.66Q5.54 -8.63 5.78 \
    -8.57V-7.69Q5.56 -7.75 5.26 -7.79Q4.96 -7.84 4.57 -7.84Q3.19 -7.84 2.44 -6.96Q1.69 -6.08 1.63 \
    -4.19H1.68Q1.91 -4.66 2.44 -5.05Q2.98 -5.44 3.88 -5.44Q5.04 -5.44 5.69 -4.73Q6.35 -4.02 6.35 \
    -2.78Q6.35 -1.46 5.62 -0.67Q4.9 0.12 3.61 0.12Q2.63 0.12 1.97 -0.38Q1.32 -0.88 0.99 \
    -1.73Q0.66 -2.58 0.66 -3.64ZM3.59 -0.76Q4.4 -0.76 4.85 -1.28Q5.3 -1.81 5.3 -2.77Q5.3 -3.61 \
    4.89 -4.09Q4.48 -4.57 3.64 -4.57Q3.05 -4.57 2.63 -4.34Q2.21 -4.1 1.99 -3.75Q1.76 -3.4 1.76 \
    -3.06Q1.76 -2.75 1.85 -2.36Q1.93 -1.97 2.14 -1.6Q2.34 -1.24 2.69 -1Q3.05 -0.76 3.59 -0.76Z",
   "M1.84 0 5.16 -7.66H0.61V-8.57H6.31V-7.93L2.95 0Z",
   "M3.46 -8.69Q4.6 -8.69 5.29 -8.17Q5.99 -7.66 5.99 -6.68Q5.99 -5.89 5.5 -5.39Q5.02 -4.9 4.2 \
    -4.56Q4.79 -4.32 5.26 -4Q5.72 -3.68 5.99 -3.25Q6.26 -2.81 6.26 -2.21Q6.26 -1.14 5.49 \
    -0.51Q4.72 0.12 3.41 0.12Q2.09 0.12 1.36 -0.51Q0.62 -1.14 0.62 -2.16Q0.62 -3.11 1.18 \
    -3.65Q1.73 -4.2 2.62 -4.54Q2.15 -4.75 1.76 -5.03Q1.37 -5.32 1.13 -5.72Q0.9 -6.12 0.9 \
    -6.67Q0.9 -7.31 1.22 -7.76Q1.55 -8.21 2.12 -8.45Q2.7 -8.69 3.46 -8.69ZM3.44 -7.87Q2.78 -7.87 \
    2.35 -7.54Q1.91 -7.2 1.91 -6.59Q1.91 -6.01 2.34 -5.65Q2.77 -5.28 3.46 -5.02Q4.18 -5.33 4.58 \
    -5.68Q4.98 -6.04 4.98 -6.61Q4.98 -7.24 4.57 -7.55Q4.15 -7.87 3.44 -7.87ZM1.63 -2.2Q1.63 -1.5 \
    2.12 -1.1Q2.6 -0.7 3.41 -0.7Q4.25 -0.7 4.76 -1.09Q5.27 -1.48 5.27 -2.22Q5.27 -2.86 4.82 \
    -3.27Q4.38 -3.68 3.68 -3.96L3.42 -4.07Q2.92 -3.89 2.51 -3.64Q2.11 -3.4 1.87 -3.04Q1.63 -2.69 \
    1.63 -2.2Z",
   "M6.24 -4.91Q6.24 -2.32 5.2 -1.09Q4.16 0.13 2.32 0.13Q1.99 0.13 1.64 0.1Q1.3 0.07 1.06 \
    0.01V-0.89Q1.28 -0.82 1.6 -0.77Q1.91 -0.73 2.27 -0.73Q3.7 -0.73 4.45 -1.63Q5.21 -2.52 5.27 \
    -4.4H5.22Q4.99 -3.91 4.45 -3.52Q3.91 -3.13 2.99 -3.13Q1.85 -3.13 1.2 -3.85Q0.55 -4.56 0.55 \
    -5.81Q0.55 -7.12 1.28 -7.9Q2 -8.69 3.3 -8.69Q4.27 -8.69 4.93 -8.2Q5.58 -7.7 5.91 -6.85Q6.24 \
    -5.99 6.24 -4.91ZM3.32 -7.81Q2.48 -7.81 2.04 -7.29Q1.6 -6.77 1.6 -5.81Q1.6 -4.97 2.02 \
    -4.48Q2.44 -3.98 3.28 -3.98Q3.84 -3.98 4.26 -4.23Q4.68 -4.48 4.91 -4.83Q5.14 -5.18 5.14 \
    -5.52Q5.14 -5.83 5.05 -6.22Q4.97 -6.61 4.76 -6.97Q4.56 -7.33 4.21 -7.57Q3.86 -7.81 3.32 -7.81Z",
];
const DIGIT_WIDTH: f32 = 6.912;
const DIGIT_HEIGHT: f32 = 8.57;
/// An icon's size, and the gap between it and its count.
const ICON: f32 = 12.0;
const GAP: f32 = 4.0;
/// A line's height, that of the original's text.
const LINE: f32 = 16.0;
/// The side of the square a tile draws its icon in, and the widest a line can
/// get inside the tile around that. Wider ones are drawn smaller.
const SIDE: f32 = 26.0;
const WIDEST: f32 = 36.0;

/// One count beside its icon.
struct Count {
   icon:  &'static [&'static str],
   noun:  &'static str,
   count: usize,
}

impl Count {
   fn width(&self) -> f32 {
      let digits = self
         .count
         .to_string()
         .bytes()
         .fold(0.0, |wide, _| wide + DIGIT_WIDTH);
      ICON + GAP + digits
   }

   /// Its icon and digits around the point `x`, `y`.
   fn draw(&self, x: f32, y: f32) -> String {
      let mut left = x - self.width() / 2.0;
      let mut out = format!(
         "<g transform='translate({left:.2} {:.2}) scale(.5)'>",
         y - ICON / 2.0
      );
      for path in self.icon {
         out.push_str(&format!("<path d='{path}'/>"));
      }
      out.push_str("</g>");
      left += ICON + GAP;
      let base = y + DIGIT_HEIGHT / 2.0;
      for digit in self.count.to_string().bytes() {
         out.push_str(&format!(
            "<path transform='translate({left:.2} {base:.2})' d='{}'/>",
            DIGITS[usize::from(digit - b'0')]
         ));
         left += DIGIT_WIDTH;
      }
      out
   }
}

#[derive(Default)]
struct State {
   /// Hears the tile's presses, which do nothing, as the host wants of a tile.
   tile:  Option<Listener>,
   /// The tile as last drawn.
   drawn: Option<String>,
   /// The plain button, where there is no tile.
   node:  Option<(Node, Mounted)>,
   hooks: Vec<Subscription>,
   /// Whether a count of the servers is on its way, as they come in bursts.
   asked: bool,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn button(label: String) -> Component {
   Component::Button(Button {
      label,
      icon: None,
      style: ButtonStyle::Secondary,
      active: false,
      disabled: false,
   })
}

const SERVERS: &str = "SELECT count(*) FROM guilds";
/// Discord writes its cache a few seconds after a server comes or goes.
const CACHE_LAG_MS: u32 = 5_000;

async fn count_servers() -> Option<usize> {
   let rows = sql(SERVERS.to_owned(), Vec::new())
      .await
      .inspect_err(|err| write(Level::Warn, &format!("server-list-indicators: {err}")))
      .ok()?;
   match rows.rows.first()?.first()? {
      Cell::Integer(count) => usize::try_from(*count).ok(),
      _ => None,
   }
}

/// What the mode picked counts, friends first.
async fn counts() -> Vec<Count> {
   let (friends, servers) = match Options::load().mode {
      Mode::Friends => (true, false),
      Mode::Servers => (false, true),
      Mode::Both => (true, true),
   };
   let mut counts = Vec::new();
   if friends {
      counts.push(Count {
         icon:  &FRIENDS_ICON,
         noun:  "Friends",
         count: online_friends()
            .and_then(|count| usize::try_from(count).ok())
            .unwrap_or_default(),
      });
   }
   if servers {
      counts.push(Count {
         icon:  &SERVER_ICON,
         noun:  "Servers",
         count: count_servers().await.unwrap_or_default(),
      });
   }
   counts
}

fn words(counts: &[Count], between: &str) -> String {
   counts
      .iter()
      .map(|count| format!("{} {}", count.count, count.noun))
      .collect::<Vec<_>>()
      .join(between)
}

/// The arguments that draw `counts` as the tile. The picture has no double
/// quotes, so it goes into the JSON as it is.
fn tile(counts: &[Count]) -> String {
   let widest = counts.iter().map(Count::width).fold(WIDEST, f32::max);
   let side = SIDE * widest / WIDEST;
   let mut y = side / 2.0;
   for _ in counts.iter().skip(1) {
      y -= LINE / 2.0;
   }
   let mut picture = String::new();
   for count in counts {
      picture.push_str(&count.draw(side / 2.0, y));
      y += LINE;
   }
   format!(
      r#"{{"id":"{TILE}","label":"{}","icon":"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {side:.2} {side:.2}' overflow='visible'>{picture}</svg>"}}"#,
      words(counts, ", ")
   )
}

/// Draws `counts` as a tile, false where the host can't.
fn draw_tile(counts: &[Count]) -> bool {
   if STATE.with_borrow(|state| state.tile.is_none()) {
      return false;
   }
   let args = tile(counts);
   if STATE.with_borrow(|state| state.drawn.as_ref() == Some(&args)) {
      return true;
   }
   match call(Surface::Menus.name(), MenusOp::ServerButton.name(), &args) {
      Ok(_) => {
         STATE.with_borrow_mut(|state| state.drawn = Some(args));
         true
      },
      Err(err) => {
         write(
            Level::Info,
            &format!("server-list-indicators: no tile: {}", err.name()),
         );
         // Its tile goes with the listener.
         STATE.with_borrow_mut(|state| {
            state.tile = None;
            state.drawn = None;
         });
         false
      },
   }
}

fn draw_button(counts: &[Count]) {
   let button = button(words(counts, "\n"));
   let drawn = STATE.with_borrow(|state| state.node.as_ref().map(|(node, _)| node.update(&button)));
   match drawn {
      Some(Ok(())) => return,
      Some(Err(err)) => {
         write(Level::Warn, &format!("server-list-indicators: {err}"));
         return;
      },
      None => {},
   }
   let mounted = Node::create(Hook::Button.into(), &button)
      .and_then(|node| mount(Slot::ServerList.name(), &node).map(|mounted| (node, mounted)));
   match mounted {
      Ok(node) => STATE.with_borrow_mut(|state| state.node = Some(node)),
      Err(err) => {
         write(
            Level::Info,
            &format!(
               "server-list-indicators: no server list button: {}",
               err.name()
            ),
         );
      },
   }
}

async fn refresh() {
   let counts = counts().await;
   if !draw_tile(&counts) {
      draw_button(&counts);
   }
}

struct ServerListIndicators;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, surfaces],
   settings: Options,
   description: "Add online friend count or server count in the server list",
   version: "1.2.1",
   min_sunbird: "2026.12.20.1823",
   author: "hadros, port of Vencord's ServerListIndicators by Rini",
   tags: Hook,
)]
impl Plugin for ServerListIndicators {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let hooks = [
         (Hook::Presence, Gateway::PresenceUpdate.name()),
         // Discord tells which friends are online in it, after it connects.
         (Hook::Presence, Gateway::ReadySupplemental.name()),
         (Hook::Servers, Gateway::GuildCreate.name()),
         (Hook::Servers, "GUILD_DELETE"),
      ]
      .into_iter()
      .filter_map(|(hook, event)| subscribe(hook.into(), event, all).ok())
      .collect();
      let tile = listen(
         Hook::Tile.into(),
         Surface::Menus.name(),
         MenusKind::ServerButton.name(),
         "null",
      )
      .ok();
      STATE.with_borrow_mut(|state| {
         state.hooks = hooks;
         state.tile = tile;
      });
      defer(0, 0);
      Ok(())
   }

   async fn deferred(_tag: Hook, _id: u64) {
      loop {
         refresh().await;
         sleep(30_000).await;
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      if tag == Hook::Servers {
         if STATE.with_borrow_mut(|state| std::mem::replace(&mut state.asked, true)) {
            return;
         }
         sleep(CACHE_LAG_MS).await;
         STATE.with_borrow_mut(|state| state.asked = false);
         refresh().await;
         return;
      }
      // A friend's presence comes without a server, a member's with one.
      if payload.guild().is_none() {
         refresh().await;
      }
   }

   async fn ui_event(_tag: Hook, event: Event, _place: Place) {
      if matches!(event, Event::Press) {
         refresh().await;
      }
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      refresh().await;
   }
}
