mod list;

use std::{
   cell::{
      Cell as Slot,
      RefCell,
   },
   collections::HashMap,
};

use sunbird::plugin::{
   discord::get,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      defer,
      now,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   surfaces::call,
   ui::{
      Decorator,
      Glyph,
      GlyphArt,
      Piece,
      Rendered,
      current_place,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationsOp,
   Detail,
   Event,
   PieceDetail,
   Surface,
   USER_SETTINGS,
   UserSettings,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "toolTip",
      title = "Tool Tip",
      description = "Show member count on the server tooltip",
      default = true
   )]
   tooltip:        bool,
   #[setting(
      key = "memberList",
      title = "Member List",
      description = "Show member count in the member list",
      default = true
   )]
   member_list:    bool,
   #[setting(
      key = "voiceActivity",
      title = "Voice Activity",
      description = "Show voice activity with member count in the member list",
      default = true
   )]
   voice_activity: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Tooltip,
   MemberList,
   Lists,
   Voice,
   Recount,
}

/// The dot and ring have the colors of Discord's status icons, and the numbers
/// those of its green and gray text.
const ONLINE_DOT: u32 = 0xFF43_A25A;
const OFFLINE_RING: u32 = 0xFF82_838B;
const ONLINE: u32 = 0xFF23_A55A;
const OFFLINE: u32 = 0xFF80_848E;
const DOT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="7.6"/></svg>"#;
const RING: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill-rule="evenodd" d="M12 4.1a7.9 7.9 0 1 0 0 15.8a7.9 7.9 0 1 0 0-15.8zm0 3.2a4.7 4.7 0 1 1 0 9.4a4.7 4.7 0 1 1 0-9.4z"/></svg>"#;

/// The original's microphone, in the gray of its count.
const VOICE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><path d="M15.6668 3C14.2523 3 12.8958 3.5619 11.8956 4.5621C10.8954 5.56229 10.3335 6.91884 10.3335 8.33333V13.6666C10.3335 15.0811 10.8954 16.4378 11.8956 17.438C12.8958 18.4381 14.2523 19 15.6668 19C17.0813 19 18.4378 18.4381 19.438 17.438C20.4382 16.4378 21.0001 15.0811 21.0001 13.6666V8.33333C21.0001 6.91884 20.4382 5.56229 19.438 4.5621C18.4378 3.5619 17.0813 3 15.6668 3Z"/><path d="M7.66667 13.6666C7.66667 13.313 7.52619 12.9739 7.27614 12.7238C7.02609 12.4738 6.68695 12.3333 6.33333 12.3333C5.97971 12.3333 5.64057 12.4738 5.39052 12.7238C5.14047 12.9739 5 13.313 5 13.6666C4.99911 16.2653 5.94692 18.7749 7.66545 20.7243C9.38399 22.6736 11.7551 23.9285 14.3334 24.2533V27H11.6667C11.3131 27 10.9739 27.1404 10.7239 27.3905C10.4738 27.6405 10.3334 27.9797 10.3334 28.3333C10.3334 28.6869 10.4738 29.0261 10.7239 29.2761C10.9739 29.5262 11.3131 29.6666 11.6667 29.6666H19.6667C20.0203 29.6666 20.3595 29.5262 20.6095 29.2761C20.8596 29.0261 21 28.6869 21 28.3333C21 27.9797 20.8596 27.6405 20.6095 27.3905C20.3595 27.1404 20.0203 27 19.6667 27H17V24.2533C19.5783 23.9285 21.9494 22.6736 23.6679 20.7243C25.3864 18.7749 26.3343 16.2653 26.3334 13.6666C26.3334 13.313 26.1929 12.9739 25.9428 12.7238C25.6928 12.4738 25.3536 12.3333 25 12.3333C24.6464 12.3333 24.3073 12.4738 24.0572 12.7238C23.8072 12.9739 23.6667 13.313 23.6667 13.6666C23.6667 15.7884 22.8238 17.8232 21.3235 19.3235C19.8233 20.8238 17.7884 21.6666 15.6667 21.6666C13.545 21.6666 11.5101 20.8238 10.0098 19.3235C8.50952 17.8232 7.66667 15.7884 7.66667 13.6666Z"/></svg>"#;

const NBSP: char = '\u{a0}';

const SEPARATORS: [(&str, char); 23] = [
   ("fr", NBSP),
   ("cs", NBSP),
   ("fi", NBSP),
   ("hu", NBSP),
   ("no", NBSP),
   ("pl", NBSP),
   ("ru", NBSP),
   ("sv", NBSP),
   ("uk", NBSP),
   ("bg", NBSP),
   ("da", '.'),
   ("de", '.'),
   ("el", '.'),
   ("es", '.'),
   ("hr", '.'),
   ("id", '.'),
   ("it", '.'),
   ("lt", '.'),
   ("nl", '.'),
   ("pt", '.'),
   ("ro", '.'),
   ("tr", '.'),
   ("vi", '.'),
];

/// How long the counts are kept before a tooltip asks for them again.
const FRESH_MS: u64 = 5 * 60_000;
/// The most servers `/users/@me/guilds` returns at once.
const PAGE: usize = 200;

#[derive(Clone, Default)]
struct Counts {
   members: Option<u64>,
   online:  Option<u64>,
}

struct State {
   counts:     HashMap<u64, Counts>,
   /// When `counts` came, 0 before they have.
   fetched_at: u64,
   /// Whether a fetch is running, so tooltips opening meanwhile start none.
   fetching:   bool,
   separator:  Option<char>,
   tooltip:    Option<Decorator>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State {
      counts:     HashMap::new(),
      fetched_at: 0,
      fetching:   false,
      separator:  None,
      tooltip:    None,
   });
}

fn number_of(record: &Value, key: &str) -> Option<u64> {
   record.get(key).and_then(|value| value.unsigned())
}

fn grouped(n: u64, separator: char) -> String {
   let digits = n.to_string();
   let mut out = String::new();
   for (index, digit) in digits.chars().enumerate() {
      if index > 0 && (digits.len() - index).is_multiple_of(3) {
         out.push(separator);
      }
      out.push(digit);
   }
   out
}

fn tooltip_row(guild: u64) -> Option<Rendered> {
   let (counts, separator) = STATE.with_borrow(|state| {
      (
         state.counts.get(&guild).cloned(),
         state.separator.unwrap_or(','),
      )
   });
   let counts = counts?;
   let members = counts.members?;
   let icon = |svg: &str, color: u32| {
      Piece {
         text:  String::new(),
         color: None,
         icons: vec![Glyph {
            art:   GlyphArt::Svg(svg.to_owned()),
            color: Some(color),
            uri:   None,
         }],
      }
   };
   let number = |n: Option<u64>, color: u32| {
      Piece {
         text:  n.map_or_else(|| "?".to_owned(), |n| grouped(n, separator)),
         color: Some(color),
         icons: Vec::new(),
      }
   };
   let pieces = vec![
      icon(DOT, ONLINE_DOT),
      number(counts.online, ONLINE),
      // A wider gap between the two counts than within each.
      Piece {
         text:  "  ".to_owned(),
         color: None,
         icons: Vec::new(),
      },
      icon(RING, OFFLINE_RING),
      number(Some(members), OFFLINE),
   ];
   Some(Rendered { pieces, tint: None })
}

/// The widget over the member list, while it's on.
#[derive(Default)]
struct Widget {
   decorator: Option<Decorator>,
   hooks:     Vec<Subscription>,
   shown:     HashMap<u64, list::Shown>,
   counting:  bool,
}

thread_local! {
   static WIDGET: RefCell<Widget> = RefCell::default();
   static VOICES: Slot<bool> = const { Slot::new(true) };
   /// Counts begun, and the newest whose result stands or that is void.
   static COUNTS: Slot<(u64, u64)> = const { Slot::new((0, 0)) };
}

/// Draws the counts over the member list, or stops.
fn show_list(on: bool) {
   let old = WIDGET.take();
   drop(old);
   void_counts();
   if !on {
      return;
   }
   let decorator = match decorate(
      Hook::MemberList.into(),
      Decoration::MemberListTop.name(),
      0,
   ) {
      Ok(decorator) => decorator,
      Err(err) => {
         write(
            Level::Info,
            &format!("no counts over the member list here: {}", err.name()),
         );
         return;
      },
   };
   let all = Filter {
      channel: None,
      guild:   None,
      author:  None,
   };
   let hooks = [
      (Hook::Lists, "GUILD_MEMBER_LIST_UPDATE"),
      (Hook::Lists, "THREAD_MEMBER_LIST_UPDATE"),
      (Hook::Voice, Event::VoiceStateUpdate.name()),
      (Hook::Voice, Event::VoiceStateUpdateBatch.name()),
   ]
   .into_iter()
   .filter_map(|(hook, event)| subscribe(hook.into(), event, all).ok())
   .collect();
   WIDGET.set(Widget {
      decorator: Some(decorator),
      hooks,
      ..Widget::default()
   });
}

/// Has the open channel counted again, once for all that came meanwhile.
fn recount() {
   let start = WIDGET.with_borrow_mut(|widget| {
      let start = !widget.counting && widget.decorator.is_some();
      widget.counting |= start;
      start
   });
   if start {
      defer(Hook::Recount.into(), 0);
   }
}

/// Has the counts on their way come to nothing.
fn void_counts() {
   COUNTS.set((COUNTS.get().0, COUNTS.get().0));
}

async fn count_open() {
   let turn = COUNTS.get().0 + 1;
   COUNTS.set((turn, COUNTS.get().1));
   WIDGET.with_borrow_mut(|widget| widget.counting = false);
   let Some(channel) = current_place().channel else {
      return;
   };
   if STATE.with_borrow(|state| state.separator.is_none()) {
      localize().await;
   }
   let Some(mut shown) = list::count(channel, VOICES.get()).await else {
      return;
   };
   if shown.online.is_none() || shown.total.is_none() {
      refresh(shown.guild);
      let counts = STATE.with_borrow(|state| state.counts.get(&shown.guild).cloned());
      let counts = counts.unwrap_or_default();
      shown.online = shown.online.or(counts.online);
      shown.total = shown.total.or(counts.members);
   }
   // A newer count, or another account's, came first.
   if COUNTS.get().1 >= turn {
      return;
   }
   COUNTS.set((COUNTS.get().0, turn));
   WIDGET.with_borrow_mut(|widget| {
      if widget.shown.insert(channel, shown) != Some(shown)
         && let Some(decorator) = &widget.decorator
      {
         decorator.invalidate(Some(channel));
      }
   });
}

/// Fetches every server's counts for `guild` when those kept are old.
fn refresh(guild: u64) {
   let stale = STATE.with_borrow_mut(|state| {
      let stale = !state.fetching && now().saturating_sub(state.fetched_at) > FRESH_MS;
      state.fetching |= stale;
      stale
   });
   if stale {
      defer(Hook::Tooltip.into(), guild);
   }
}

/// The original's widget: a dot, a ring and a microphone with their counts,
/// each with its tooltip.
fn list_row(channel: u64) -> Option<Rendered> {
   let shown = WIDGET.with_borrow(|widget| widget.shown.get(&channel).copied());
   if shown.is_none() {
      recount();
   }
   let shown = shown?;
   let total = shown.total?;
   let separator = STATE.with_borrow(|state| state.separator.unwrap_or(','));
   let online = shown
      .online
      .map_or_else(|| "?".to_owned(), |online| grouped(online, separator));
   let total = grouped(total, separator);
   let voice = grouped(shown.voice, separator);
   let mut parts = vec![
      (DOT, ONLINE_DOT, ONLINE, &online, format!("{online} online in this channel")),
      (RING, OFFLINE_RING, OFFLINE, &total, format!("{total} total server members")),
   ];
   if shown.voice > 0 {
      parts.push((VOICE, OFFLINE, OFFLINE, &voice, format!("{voice} members in voice")));
   }
   let details = parts
      .iter()
      .map(|(.., tooltip)| {
         PieceDetail {
            tooltip: Some(tooltip),
            ..PieceDetail::default()
         }
      })
      .collect::<Vec<_>>();
   let _ = call(
      Surface::Decorations.name(),
      DecorationsOp::Detail.name(),
      &Detail {
         pieces: &details,
         ..Detail::default()
      }
      .json(),
   );
   let pieces = parts
      .iter()
      .map(|(svg, icon, color, text, _)| {
         Piece {
            text:  (*text).clone(),
            color: Some(*color),
            icons: vec![Glyph {
               art:   GlyphArt::Svg((*svg).to_owned()),
               color: Some(*icon),
               uri:   None,
            }],
         }
      })
      .collect();
   Some(Rendered { pieces, tint: None })
}

/// The account's language, for the thousands separator.
async fn localize() {
   let settings = sql(USER_SETTINGS.to_owned(), Vec::new()).await.ok();
   let locale = settings
      .as_ref()
      .and_then(|rows| rows.rows.first()?.first())
      .and_then(|cell| {
         match cell {
            Cell::Blob(proto) => UserSettings::new(proto).locale(),
            _ => None,
         }
      })
      .unwrap_or_default();
   let language = locale.split('-').next().unwrap_or("");
   let separator = SEPARATORS
      .iter()
      .find(|(key, _)| *key == language)
      .map_or(',', |(_, separator)| *separator);
   STATE.with_borrow_mut(|state| state.separator = Some(separator));
}

/// Every server's counts from `/users/@me/guilds`, one request per
/// [`PAGE`] servers, so the first tooltip draws both counts together and the
/// rest draw at once.
async fn fetch() -> Result<(), String> {
   if STATE.with_borrow(|state| state.separator.is_none()) {
      localize().await;
   }
   let mut counts = HashMap::new();
   let mut after = String::new();
   loop {
      let res = get(format!("/users/@me/guilds?with_counts=true&limit={PAGE}{after}"))
         .await
         .map_err(|err| err.name().to_owned())?;
      if res.status != 200 {
         return Err(format!("HTTP {}", res.status));
      }
      let page = Value::parse(&res.body).ok_or("guild list is not JSON")?.items();
      let mut last = None;
      for guild in &page {
         let Some(id) = guild.get("id").and_then(|id| id.text()) else {
            continue;
         };
         let Ok(id) = id.parse::<u64>() else {
            continue;
         };
         counts.insert(id, Counts {
            members: number_of(guild, "approximate_member_count"),
            online:  number_of(guild, "approximate_presence_count"),
         });
         last = Some(id);
      }
      match last {
         Some(last) if page.len() == PAGE => after = format!("&after={last}"),
         _ => break,
      }
   }
   STATE.with_borrow_mut(|state| {
      state.counts = counts;
      state.fetched_at = now();
      if let Some(tooltip) = &state.tooltip {
         tooltip.invalidate(None);
      }
   });
   recount();
   Ok(())
}

/// Draws the counts in server tooltips, or stops.
fn show(enabled: bool) -> Result<(), String> {
   let tooltip = if enabled {
      Some(decorate(
         Hook::Tooltip.into(),
         Decoration::ServerTooltip.name(),
         0,
      )?)
   } else {
      None
   };
   STATE.with_borrow_mut(|state| state.tooltip = tooltip);
   Ok(())
}

struct MemberCount;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_read, gateway, surfaces],
   description: "Shows the number of online members, total members, and users in voice channels on the server - in the member list and tooltip.",
   version: "1.3.0",
   author: "acasamit",
   tags: Hook,
   settings: Options,
)]
impl Plugin for MemberCount {
   async fn init() -> Result<(), String> {
      let options = Options::load();
      VOICES.set(options.voice_activity);
      show_list(options.member_list);
      show(options.tooltip)
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      match key {
         OptionsKey::MemberList => show_list(options.member_list),
         OptionsKey::VoiceActivity => {
            VOICES.set(options.voice_activity);
            recount();
         },
         OptionsKey::Tooltip => {
            if let Err(err) = show(options.tooltip) {
               write(Level::Warn, &format!("member-count: {err}"));
            }
         },
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let of = if tag == Hook::Voice {
         payload.guild()
      } else {
         let Some(guild) = list::note(payload) else {
            return;
         };
         Some(guild)
      };
      // The other servers' come all the time, and show nowhere.
      if of.is_none() || of == current_place().guild {
         recount();
      }
   }

   async fn account_switched(_user: u64) {
      list::forget();
      void_counts();
      WIDGET.with_borrow_mut(|widget| widget.shown.clear());
   }

   fn render(tag: Hook, id: u64) -> Option<Rendered> {
      if tag == Hook::MemberList {
         return list_row(id);
      }
      refresh(id);
      tooltip_row(id)
   }

   async fn deferred(tag: Hook, _id: u64) {
      if tag == Hook::Recount {
         count_open().await;
         return;
      }
      if let Err(err) = fetch().await {
         write(Level::Warn, &format!("member-count: {err}"));
      }
      STATE.with_borrow_mut(|state| state.fetching = false);
   }
}
