//! Port of Equicord's CustomStatusTimeouts by Kiri and thororen.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/customStatusTimeouts

mod status;
mod timeouts;
mod told;

use std::cell::{
   Cell,
   RefCell,
};

use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
      now,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   storage,
   types::Icon,
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      add_status_action,
      discord_texts,
   },
};
use sunbird_sdk::Event;
use timeouts::{
   Extra,
   OWN,
   Timeout,
   build,
};

/// Where the statuses that end are kept, by account.
const ENDS: &str = "ends";
/// The most `host.sleep` takes.
const NAP_MS: u64 = 3_600_000;
/// How long until a status Discord did not take is set again.
const RETRY_MS: u32 = 60_000;
/// How long Discord takes to tell of each status picked shortly after another.
const SETTLE_MS: u32 = 3_000;
/// The `deferred` id that checks which status was picked. Waits count from 1.
const CHECK: u64 = 0;

/// Discord's mark for a status, in the color it has in the dark theme.
macro_rules! mark {
   ($color:literal, $path:literal) => {
      concat!(
         "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path fill=\"",
         $color,
         "\" fill-rule=\"evenodd\" d=\"",
         $path,
         "\"/></svg>"
      )
   };
}

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Status {
   Idle,
   DoNotDisturb,
   Invisible,
}

impl Status {
   const ALL: [Self; 3] = [Self::Idle, Self::DoNotDisturb, Self::Invisible];

   const fn name(self) -> &'static str {
      match self {
         Self::Idle => "idle",
         Self::DoNotDisturb => "dnd",
         Self::Invisible => "invisible",
      }
   }

   /// What Discord draws before it in its own menu.
   const fn mark(self) -> &'static str {
      match self {
         Self::Idle => {
            mark!(
               "#ca9654",
               "M12.303 7.009a5 5 0 1 1-5.294 5.294 3.75 3.75 0 0 0 5.294-5.294Z"
            )
         },
         Self::DoNotDisturb => {
            mark!(
               "#d83a42",
               "M12 7a5 5 0 1 0 0 10 5 5 0 0 0 0-10Zm-2.5 3.75h5a1.25 1.25 0 0 1 0 2.5h-5a1.25 1.25 0 0 1 0-2.5Z"
            )
         },
         Self::Invisible => {
            mark!(
               "#82838b",
               "M12 7a5 5 0 1 0 0 10 5 5 0 0 0 0-10Zm0 2.5a2.5 2.5 0 1 1 0 5 2.5 2.5 0 0 1 0-5Z"
            )
         },
      }
   }

   /// The key of Discord's name for it, and its English.
   const fn text(self) -> (&'static str, &'static str) {
      match self {
         Self::Idle => ("STATUS_IDLE", "Idle"),
         Self::DoNotDisturb => ("STATUS_DND", "Do Not Disturb"),
         Self::Invisible => ("STATUS_INVISIBLE", "Invisible"),
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "showForeverOnTop",
      title = "Show Forever On Top",
      description = "Show the Forever option at the top of the list instead of the bottom.",
      default = true
   )]
   show_forever_on_top: bool,
   #[setting(
      key = "extraSeconds",
      title = "Extra Seconds",
      description = "Extra seconds to add, separated by a comma (e.g. 5, 10, 30)",
      default = "15, 30, 45"
   )]
   extra_seconds:       String,
   #[setting(
      key = "extraMinutes",
      title = "Extra Minutes",
      description = "Extra minutes to add, separated by a comma (e.g. 5, 10, 30)",
      default = "5, 10, 30"
   )]
   extra_minutes:       String,
   #[setting(
      key = "extraHours",
      title = "Extra Hours",
      description = "Extra hours to add, separated by a comma (e.g. 2, 4, 6, 12)",
      default = "2, 4, 6, 12"
   )]
   extra_hours:         String,
   #[setting(
      key = "extraDays",
      title = "Extra Days",
      description = "Extra days to add, separated by a comma (e.g. 1, 2)",
      default = "1, 2"
   )]
   extra_days:          String,
}

thread_local! {
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static TIMEOUTS: RefCell<Vec<Timeout>> = const { RefCell::new(Vec::new()) };
   /// Counts what the wait for a status to end follows, so an older wait stops.
   static WAITS: Cell<u64> = const { Cell::new(0) };
}

fn choice(label: String, icon: Option<Icon>) -> Choice {
   Choice {
      label,
      icon,
      danger: false,
   }
}

fn add_rows(options: &Options) -> Result<(), String> {
   let asked = Status::ALL
      .iter()
      .map(|status| status.text())
      .chain(OWN.iter().map(|(key, english, _)| (*key, *english)))
      .map(|(key, english)| (key.to_owned(), english.to_owned()))
      .collect::<Vec<_>>();
   let mut texts = discord_texts(&asked).into_iter();
   let names = texts.by_ref().take(Status::ALL.len()).collect::<Vec<_>>();
   let own = OWN
      .iter()
      .zip(texts)
      .map(|((_, _, duration), label)| {
         Timeout {
            label,
            duration: *duration,
         }
      })
      .collect();
   let timeouts = build(
      own,
      &Extra {
         seconds: &options.extra_seconds,
         minutes: &options.extra_minutes,
         hours:   &options.extra_hours,
         days:    &options.extra_days,
      },
      options.show_forever_on_top,
   );
   ACTIONS.take();
   let mut actions = Vec::new();
   for (status, name) in Status::ALL.into_iter().zip(names) {
      let action = add_status_action(status.into(), &MenuAction {
         row:         choice(name, Some(Icon::Svg(status.mark().to_owned()))),
         priority:    0,
         conditional: false,
         children:    timeouts
            .iter()
            .map(|timeout| choice(timeout.label.clone(), None))
            .collect(),
      })
      .map_err(|err| format!("no rows in the status menu: {}", err.name()))?;
      actions.push(action);
   }
   ACTIONS.set(actions);
   TIMEOUTS.set(timeouts);
   Ok(())
}

/// A status that ends, for one account.
struct End {
   user:   u64,
   status: String,
   at:     u64,
}

fn ends() -> Vec<End> {
   storage::get(ENDS)
      .and_then(|json| Value::parse(&json))
      .map(|ends| ends.entries())
      .unwrap_or_default()
      .iter()
      .filter_map(|(user, end)| {
         Some(End {
            user:   user.parse().ok()?,
            status: end.get("status")?.text()?,
            at:     end.get("at")?.unsigned()?,
         })
      })
      .collect()
}

/// Keeps when the status of `user` ends, and forgets it with `None`.
fn keep(user: u64, end: Option<(&str, u64)>) {
   let mut kept = ends();
   let known = kept.len();
   kept.retain(|end| end.user != user);
   if end.is_none() && kept.len() == known {
      return;
   }
   if let Some((status, at)) = end {
      kept.push(End {
         user,
         status: status.to_owned(),
         at,
      });
   }
   let json = kept
      .iter()
      .map(|end| {
         format!(
            r#""{}":{{"status":"{}","at":{}}}"#,
            end.user, end.status, end.at
         )
      })
      .collect::<Vec<_>>()
      .join(",");
   if let Err(err) = storage::set(ENDS, &format!("{{{json}}}")) {
      write(Level::Warn, &format!("keeping the end: {}", err.name()));
   }
}

fn wait() {
   WAITS.set(WAITS.get() + 1);
   defer(0, WAITS.get());
}

/// Waits for the status of the account in front to end, and puts it back to
/// online then unless another was picked.
async fn follow(turn: u64) {
   let Some(user) = current_user() else {
      return;
   };
   let mine = || WAITS.get() == turn && current_user() == Some(user);
   while mine() {
      let Some(end) = ends().into_iter().find(|end| end.user == user) else {
         return;
      };
      let left = end.at.saturating_sub(now());
      if left > 0 {
         sleep(left.min(NAP_MS) as u32).await;
         continue;
      }
      let result = match status::current().await {
         Ok(_) if !mine() => return,
         Ok(status) if status == end.status => status::set(status::ONLINE).await,
         Ok(_) => Ok(()),
         Err(err) => Err(err),
      };
      if !mine() {
         return;
      }
      match result {
         Ok(()) => keep(user, None),
         Err(err) => {
            write(Level::Warn, &format!("ending the status: {err}"));
            sleep(RETRY_MS).await;
         },
      }
   }
}

/// Forgets the end of a status once another one was picked.
async fn check() {
   sleep(SETTLE_MS).await;
   if let Some(user) = current_user()
      && let Some(end) = ends().into_iter().find(|end| end.user == user)
      && let Ok(status) = status::current().await
      && current_user() == Some(user)
      && status != end.status
   {
      keep(user, None);
   }
}

struct CustomStatusTimeouts;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, discord_write],
   description: "Adds configurable timeout presets to the status (presence) menu.",
   version: "1.0.1",
   author: "Kiri, thororen",
   min_sunbird: "2026.12.24.1700",
   tags: Status,
)]
impl Plugin for CustomStatusTimeouts {
   async fn init() -> Result<(), String> {
      add_rows(&Options::load())?;
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      HOOKS.set(vec![
         subscribe(0, Event::Ready.name(), all)?,
         subscribe(0, Event::UserSettingsProtoUpdate.name(), all)?,
      ]);
      wait();
      Ok(())
   }

   async fn deferred(_tag: Status, turn: u64) {
      if turn == CHECK {
         check().await;
      } else {
         follow(turn).await;
      }
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      if let Err(err) = add_rows(&options) {
         write(Level::Warn, &err);
      }
   }

   async fn gateway_event(_tag: Status, payload: &Payload) {
      if payload.event() == Event::Ready.name() {
         status::forget();
         wait();
         return;
      }
      if let Some(status) = status::updated(&payload.json())
         && let Some(user) = current_user()
         && ends()
            .iter()
            .any(|end| end.user == user && end.status != status)
      {
         defer(0, CHECK);
      }
   }

   async fn account_switched(_user: u64) {
      status::forget();
      wait();
   }

   async fn menu_action(tag: Status, child: Option<u32>, _target: MenuTarget, me: u64) {
      let user = current_user().unwrap_or(me);
      let duration = match child {
         None => None,
         Some(child) => {
            let picked = TIMEOUTS
               .with_borrow(|timeouts| timeouts.get(child as usize).map(|picked| picked.duration));
            let Some(duration) = picked else {
               return;
            };
            duration
         },
      };
      let status = tag.name();
      if let Err(err) = status::set(status).await {
         write(Level::Error, &format!("setting the status: {err}"));
         return;
      }
      let end = duration.map(|duration| (status, (now() as f64 + duration).max(0.0) as u64));
      keep(user, end);
      wait();
   }
}
