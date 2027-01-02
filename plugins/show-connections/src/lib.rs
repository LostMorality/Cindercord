//! Port of Equicord's ShowConnections by TheKodeToad.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/showConnections

mod layout;
mod platforms;

use std::{
   cell::RefCell,
   collections::HashMap,
};

use layout::{
   FULL,
   Fit,
   SMALL,
   surfaces,
};
use platforms::{
   COPY,
   LINK,
   Look,
   escaped,
   logo,
   look,
   page,
};
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
      observe,
   },
   entities::Body,
   host::defer,
   http,
   json::Value,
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
      Choice,
      choose,
      copy,
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   NoticesOp,
   ProfileKind,
   ProfileOp,
   Surface,
   ToastKind,
   toast_args,
};

/// Profiles kept, the oldest dropped first.
const KEPT: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Spacing {
   #[choice(value = "0", label = "Compact")]
   Compact,
   #[choice(value = "1", label = "Cozy")]
   Cozy,
   #[choice(value = "2", label = "Roomy")]
   Roomy,
}

impl Spacing {
   const fn pixels(self) -> u32 {
      match self {
         Self::Compact => 4,
         Self::Cozy => 6,
         Self::Roomy => 8,
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "iconSize",
      title = "Icon Size",
      description = "Icon size (px)",
      default = 32.0
   )]
   icon_size:        f64,
   #[setting(
      key = "iconSpacing",
      title = "Icon Spacing",
      description = "Icon margin",
      default = Spacing::Cozy
   )]
   icon_spacing:     Spacing,
   #[setting(
      key = "showGithubOrgs",
      title = "Show Github Orgs",
      description = "Show GitHub organizations the user is a member of",
      default = true
   )]
   show_github_orgs: bool,
   #[setting(
      key = "showOnModal",
      title = "Show On Modal",
      description = "Show connected accounts in the full-size profile modal",
      default = true
   )]
   show_on_modal:    bool,
}

#[derive(Clone)]
struct Connection {
   kind:     String,
   id:       String,
   name:     String,
   verified: bool,
}

/// One logo on a profile: an account, or an organization of a GitHub account.
struct Shown {
   look:    Look,
   /// Discord's own logo on a dark and a light theme.
   logo:    Option<(&'static str, &'static str)>,
   name:    String,
   tooltip: String,
   /// The pictures after the name in the tooltip, as JSON.
   marks:   String,
   page:    Option<String>,
}

#[derive(Default)]
struct State {
   profiles: Vec<(u64, Vec<Connection>)>,
   /// The organizations of each GitHub account asked about, empty meanwhile.
   orgs:     HashMap<String, Vec<String>>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static OBSERVER: RefCell<Option<Interceptor>> = const { RefCell::new(None) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

fn connections(profile: &Value) -> Vec<Connection> {
   profile
      .get("connected_accounts")
      .map(|accounts| accounts.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|account| {
         let text = |key: &str| account.get(key)?.text();
         Some(Connection {
            kind:     text("type")?,
            id:       text("id")?,
            name:     text("name")?,
            verified: account.get("verified").and_then(|on| on.boolean()) == Some(true),
         })
      })
      .collect()
}

/// Has the host ask for the buttons on profiles again.
fn refresh(user: Option<u64>) {
   let args = user.map_or_else(
      || "{}".to_owned(),
      |user| format!("{{\"user\":\"{user}\"}}"),
   );
   let _ = call(Surface::Profile.name(), ProfileOp::Refresh.name(), &args);
}

fn remember(user: u64, connections: Vec<Connection>) {
   STATE.with_borrow_mut(|state| {
      state.profiles.retain(|(known, _)| *known != user);
      if state.profiles.len() >= KEPT {
         state.profiles.remove(0);
      }
      state.profiles.push((user, connections));
   });
   refresh(Some(user));
}

fn shown(user: u64, orgs: bool) -> Vec<Shown> {
   STATE.with_borrow(|state| {
      let Some((_, connections)) = state.profiles.iter().find(|(known, _)| *known == user) else {
         return Vec::new();
      };
      let mut shown = Vec::new();
      for connection in connections {
         let Some(look) = look(&connection.kind) else {
            continue;
         };
         let mark = if connection.verified { " \u{2713}" } else { "" };
         let page = page(&connection.kind, &connection.id, &connection.name);
         // The original copies the name of an Xbox account by its icon, and
         // opens its page all the same.
         let does = if page.is_some() && connection.kind != "xbox" { LINK } else { COPY };
         let marks = if connection.verified { vec!["verified", does] } else { vec![does] };
         let logo = logo(&connection.kind);
         shown.push(Shown {
            look,
            logo,
            name: connection.name.clone(),
            tooltip: format!("{}{mark}", connection.name),
            marks: list(&marks),
            page,
         });
         if orgs && connection.kind == "github" {
            let known = state.orgs.get(&connection.name);
            shown.extend(known.into_iter().flatten().map(|org| {
               Shown {
                  look,
                  logo,
                  name: org.clone(),
                  tooltip: org.clone(),
                  marks: "[]".to_owned(),
                  page: Some(format!("https://github.com/{}", escaped(org))),
               }
            }));
         }
      }
      shown
   })
}

fn list(items: &[&str]) -> String {
   let items = items.iter().map(|item| item.to_json()).collect::<Vec<_>>();
   format!("[{}]", items.join(","))
}

/// Whether this host draws icons under the name.
fn under_name() -> bool {
   call(Surface::Profile.name(), ProfileOp::Places.name(), "null")
      .ok()
      .and_then(|places| Value::parse(&places))
      .is_some_and(|places| {
         places
            .items()
            .iter()
            .any(|place| place.text().as_deref() == Some("name"))
      })
}

/// The icons in a row under the name on `user`'s profile.
fn row(shown: &[Shown], options: &Options) -> String {
   let surfaces = if options.show_on_modal {
      ""
   } else {
      r#","surfaces":["popout","sidebar"]"#
   };
   let gap = options.icon_spacing.pixels();
   let buttons = shown
      .iter()
      .enumerate()
      .map(|(at, one)| {
         let (icon, label) = match one.look {
            Look::Mana(icon) | Look::Svg(icon) => (icon.to_json(), ""),
            Look::Name(name) => ("null".to_owned(), name),
         };
         let picture = one.logo.map_or_else(String::new, |(dark, light)| {
            format!(
               r#","picture":"platforms/{dark}.svg","picture_light":"platforms/{light}.svg""#
            )
         });
         format!(
            r#"{{"id":"{at}","label":{},"icon":{icon},"place":"name","size":{:.0},"gap":{gap},"tooltip":{},"tooltip_text":{},"tooltip_icons":{}{picture}{surfaces}}}"#,
            label.to_json(),
            options.icon_size.clamp(1.0, 256.0),
            one.tooltip.to_json(),
            one.name.to_json(),
            one.marks,
         )
      })
      .collect::<Vec<_>>();
   format!("[{}]", buttons.join(","))
}

/// The buttons on `user`'s profile, over the banner where there is no place
/// under the name.
fn buttons(user: u64) -> String {
   let options = Options::load();
   let shown = shown(user, options.show_github_orgs);
   if under_name() {
      return row(&shown, &options);
   }
   let fits = if options.show_on_modal {
      &[SMALL, FULL][..]
   } else {
      &[SMALL][..]
   };
   let mut buttons = Vec::new();
   for (at, one) in shown.iter().enumerate() {
      let surfaces = surfaces(fits, at, shown.len());
      if surfaces.is_empty() {
         break;
      }
      let (icon, label) = match one.look {
         Look::Mana(icon) | Look::Svg(icon) => (icon.to_json(), ""),
         Look::Name(name) => ("null".to_owned(), name),
      };
      buttons.push(format!(
         r#"{{"id":"{at}","label":{},"icon":{icon},"place":"banner","corner":"left","tooltip":{},"surfaces":{}}}"#,
         label.to_json(),
         one.tooltip.to_json(),
         list(&surfaces)
      ));
   }
   for fit in fits.iter().filter(|fit| shown.len() > fit.room) {
      buttons.push(format!(
         r#"{{"id":"{}","label":"+{}","place":"banner","corner":"left","surfaces":{}}}"#,
         fit.more,
         shown.len() - fit.shows(shown.len()),
         list(fit.surfaces)
      ));
   }
   format!("[{}]", buttons.join(","))
}

fn open(one: &Shown) {
   match &one.page {
      Some(page) => {
         if let Err(err) = open_url(page) {
            write(Level::Warn, &format!("opening a page: {}", err.name()));
         }
      },
      None => {
         const DONE: &str = "Copied to clipboard!";
         copy(&one.name);
         let args = toast_args(DONE, ToastKind::Success);
         if call(Surface::Notices.name(), NoticesOp::Toast.name(), &args).is_err() {
            toast(DONE);
         }
      },
   }
}

/// Lists the accounts that did not fit, and opens the one picked.
async fn open_more(user: u64, fit: &Fit) {
   let mut rest = shown(user, Options::load().show_github_orgs);
   let rest = rest.split_off(fit.shows(rest.len()));
   if rest.is_empty() {
      return;
   }
   let rows = rest
      .iter()
      .map(|one| {
         let (label, icon) = match one.look {
            Look::Mana(name) => (one.tooltip.clone(), Some(Icon::Mana(name.to_owned()))),
            Look::Svg(svg) => (one.tooltip.clone(), Some(Icon::Svg(svg.to_owned()))),
            Look::Name(name) => (format!("{name}: {}", one.tooltip), None),
         };
         Choice {
            label,
            icon,
            danger: false,
         }
      })
      .collect::<Vec<_>>();
   if let Some(picked) = choose(None, None, rows).await
      && let Some(one) = rest.get(picked as usize)
   {
      open(one);
   }
}

/// Asks GitHub for the organizations of `name`, none when that fails.
async fn fetch_orgs(name: &str) -> Vec<String> {
   let answer = http::fetch(http::Request {
      method:  http::Method::Get,
      url:     format!("https://api.github.com/users/{}/orgs", escaped(name)),
      headers: Vec::new(),
      body:    None,
   })
   .await;
   let Ok(answer) = answer else {
      return Vec::new();
   };
   if !(200..300).contains(&answer.status) {
      return Vec::new();
   }
   String::from_utf8(answer.body)
      .ok()
      .and_then(|text| Value::parse(&text))
      .map(|orgs| orgs.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|org| org.get("login")?.text())
      .collect()
}

/// The GitHub accounts of `user` whose organizations nobody asked about yet.
fn unasked(user: u64) -> Vec<String> {
   STATE.with_borrow(|state| {
      state
         .profiles
         .iter()
         .filter(|(known, _)| *known == user)
         .flat_map(|(_, connections)| connections)
         .filter(|connection| connection.kind == "github")
         .map(|connection| connection.name.clone())
         .filter(|name| !state.orgs.contains_key(name))
         .collect()
   })
}

struct ShowConnections;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [discord_read, http, surfaces],
   description: "Show connected accounts in user popouts and the DM sidebar",
   version: "1.1.0",
   author: "TheKodeToad",
   min_sunbird: "2027.01.02.0130",
)]
impl Plugin for ShowConnections {
   async fn init() -> Result<(), String> {
      OBSERVER.set(Some(observe(0, &Route {
         method:   Some(Method::Get),
         endpoint: Api::Profile.into(),
      })));
      let mut listeners = Vec::new();
      for kind in [ProfileKind::Buttons, ProfileKind::Pressed] {
         match listen(0, Surface::Profile.name(), kind.name(), "null") {
            Ok(listener) => listeners.push(listener),
            Err(err) => {
               write(
                  Level::Warn,
                  &format!("no {} on profiles: {}", kind.name(), err.name()),
               );
            },
         }
      }
      LISTENERS.set(listeners);
      Ok(())
   }

   async fn discord_response(_tag: u32, request: Request, status: u16, body: &Body) {
      if (200..300).contains(&status)
         && let Some(user) = request.user
         && let Some(profile) = body.json()
      {
         remember(user, connections(&profile));
      }
   }

   fn surface_filter(_tag: u32, _area: String, kind: String, payload: String) -> Option<String> {
      if kind != ProfileKind::Buttons.name() {
         return None;
      }
      let user = Value::parse(&payload)?.get("user")?.unsigned()?;
      if Options::load().show_github_orgs && !unasked(user).is_empty() {
         defer(0, user);
      }
      Some(buttons(user))
   }

   async fn deferred(_tag: u32, user: u64) {
      while let Some(name) = unasked(user).into_iter().next() {
         STATE.with_borrow_mut(|state| state.orgs.insert(name.clone(), Vec::new()));
         let orgs = fetch_orgs(&name).await;
         if !orgs.is_empty() {
            STATE.with_borrow_mut(|state| state.orgs.insert(name, orgs));
            refresh(Some(user));
         }
      }
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let Some(json) = Value::parse(&payload) else {
         return;
      };
      let text = |key: &str| json.get(key).and_then(|value| value.text());
      if text("what").as_deref() != Some("button") || text("mouse").as_deref() == Some("right") {
         return;
      }
      let (Some(id), Some(user)) = (
         text("id"),
         json.get("user").and_then(|user| user.unsigned()),
      ) else {
         return;
      };
      if let Some(fit) = [SMALL, FULL].iter().find(|fit| fit.more == id) {
         open_more(user, fit).await;
      } else if let Ok(at) = id.parse::<usize>()
         && let Some(one) = shown(user, Options::load().show_github_orgs).get(at)
      {
         open(one);
      }
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      refresh(None);
   }
}
