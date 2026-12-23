//! The debug shell's view of Discord's window on Windows: what is on screen
//! as a tree of named elements, input by name or position, waits, window
//! state and cropped screenshots.
//!
//! Discord publishes its interface to Windows UI Automation for screen
//! readers. That tree is what a web client's DOM is to its debugger, so it is
//! read here in one cached call. Nothing here raises the window, moves the
//! user's pointer or takes their focus.

use std::{
   sync::{
      Mutex,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::remote::{
   self,
   Reply,
};
use phoenix_ui_desktop::input::{
   self,
   Button,
   modifier,
};

mod picture;
mod tree;
pub mod window;

use tree::{
   Node,
   Tree,
};

/// What picks an element: every field given has to hold.
#[derive(Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Query {
   /// Part of the name, in any case.
   #[serde(rename = "match")]
   part: Option<String>,
   /// The whole name.
   name: Option<String>,
   role: Option<String>,
   id:   Option<String>,
   /// A client pixel the element covers.
   at:   Option<(i32, i32)>,
   /// Which of the matches, from 0.
   nth:  usize,
}

impl Query {
   fn parse(query: &str) -> Result<Self, String> {
      let get = |key| remote::query_param(query, key).filter(|value| !value.is_empty());
      let at = get("at")
         .map(|raw| {
            numbers::<2>(&raw)
               .map(Into::into)
               .ok_or_else(|| "at takes x,y".to_owned())
         })
         .transpose()?;
      Ok(Self {
         part: get("match"),
         name: get("name"),
         role: get("role"),
         id: get("id"),
         at,
         nth: count(query, "nth")?.unwrap_or(0),
      })
   }

   const fn is_empty(&self) -> bool {
      self.part.is_none()
         && self.name.is_none()
         && self.role.is_none()
         && self.id.is_none()
         && self.at.is_none()
   }

   fn takes(&self, node: &Node) -> bool {
      self
         .part
         .as_ref()
         .is_none_or(|part| node.name.to_lowercase().contains(&part.to_lowercase()))
         && self.name.as_ref().is_none_or(|name| node.name == *name)
         && self
            .role
            .as_ref()
            .is_none_or(|role| node.role.eq_ignore_ascii_case(role))
         && self.id.as_ref().is_none_or(|id| node.id == *id)
         && self.at.is_none_or(|(x, y)| node.covers(x, y))
   }

   /// The element picked, its index and how many matched. `seen` leaves out
   /// the ones that are not on screen.
   fn pick<'tree>(
      &self,
      tree: &'tree Tree,
      seen: bool,
   ) -> Result<(usize, &'tree Node, usize), String> {
      if self.is_empty() {
         return Err("say which element: match, name, role, id or at".to_owned());
      }
      let found: Vec<_> = tree
         .nodes
         .iter()
         .enumerate()
         .filter(|(_, node)| (!seen || node.is_seen()) && self.takes(node))
         .collect();
      found
         .get(self.nth)
         .map(|(index, node)| (*index, *node, found.len()))
         .ok_or_else(|| format!("no such element ({} matched)", found.len()))
   }
}

/// The whole number `key` is in a query, if it is there.
fn count(query: &str, key: &str) -> Result<Option<usize>, String> {
   remote::query_param(query, key)
      .filter(|raw| !raw.is_empty())
      .map(|raw| {
         raw.parse()
            .map_err(|_| format!("{key} takes a whole number, not {raw:?}"))
      })
      .transpose()
}

/// `N` comma-separated whole numbers.
fn numbers<const N: usize>(raw: &str) -> Option<[i32; N]> {
   raw.split(',')
      .map(|part| part.trim().parse().ok())
      .collect::<Option<Vec<i32>>>()?
      .try_into()
      .ok()
}

/// How long what a request sets off may not bring Discord to the front.
const HOLD: std::time::Duration = std::time::Duration::from_secs(8);

/// Answers the routes of this module, or `None` for any other.
pub fn route(method: &str, path: &str, query: &str, body: &[u8]) -> Option<Reply> {
   if method == "POST" {
      crate::quiet::hold(HOLD);
   }
   if method == "POST" && matches!(path, "/ui/click" | "/ui/input" | "/ui/press") {
      *DRIVEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
   }
   let done = match (method, path) {
      ("GET", "/ui/state") => Ok(window::state()),
      ("GET", "/ui/tree") => show(query),
      ("GET", "/ui/screen") => screen(query),
      ("POST", "/ui/click") => parsed(body).and_then(|on| click(&on)),
      ("POST", "/ui/input") => parsed(body).and_then(send),
      ("POST", "/ui/press") => parsed(body).and_then(|on| press(&on)),
      ("POST", "/ui/wait") => parsed(body).and_then(|on| wait(&on)),
      ("POST", "/ui/window") => parsed(body).and_then(window::change),
      _ => return None,
   };
   Some(done.unwrap_or_else(|message| remote::err("400 Bad Request", &message)))
}

fn parsed<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, String> {
   serde_json::from_slice(body).map_err(|err| format!("the JSON body does not fit: {err}"))
}

/// `GET /ui/tree`: the elements a query takes, all without one.
fn show(query: &str) -> Result<Reply, String> {
   #[derive(serde::Serialize)]
   struct Shown<'tree> {
      total:   usize,
      matched: usize,
      nodes:   Vec<&'tree Node>,
   }
   let wanted = Query::parse(query)?;
   let limit = count(query, "limit")?;
   let tree = Tree::read()?;
   let mut nodes: Vec<_> = tree
      .nodes
      .iter()
      .filter(|node| wanted.takes(node))
      .collect();
   let matched = nodes.len();
   nodes.truncate(limit.unwrap_or(usize::MAX));
   if remote::query_param(query, "text").is_some_and(|value| value == "1") {
      let text: Vec<String> = nodes.iter().map(|node| node.line()).collect();
      return Ok((
         "200 OK",
         "text/plain; charset=utf-8",
         text.join("\n").into_bytes(),
      ));
   }
   Ok(remote::ok_json(&Shown {
      total: tree.nodes.len(),
      matched,
      nodes,
   }))
}

/// What an input went to.
#[derive(serde::Serialize)]
struct Hit<'tree> {
   x:       i32,
   y:       i32,
   #[serde(skip_serializing_if = "Option::is_none")]
   element: Option<&'tree Node>,
   #[serde(skip_serializing_if = "Option::is_none")]
   matched: Option<usize>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Click {
   #[serde(default)]
   on:     Option<Query>,
   #[serde(default)]
   x:      Option<i32>,
   #[serde(default)]
   y:      Option<i32>,
   #[serde(default)]
   button: Option<String>,
   #[serde(default)]
   count:  u8,
   #[serde(default)]
   mods:   Vec<Held>,
   /// Only points at it.
   #[serde(default)]
   hover:  bool,
}

/// `POST /ui/click`: the middle of an element, or `x`,`y` from its corner
/// (from the window's without an element).
fn click(click: &Click) -> Result<Reply, String> {
   let button = match click.button.as_deref() {
      None | Some("left") => Button::Left,
      Some("right") => Button::Right,
      Some("middle") => Button::Middle,
      Some(other) => return Err(format!("no mouse button is called {other:?}")),
   };
   let tree = click.on.is_some().then(Tree::read).transpose()?;
   let picked = tree
      .as_ref()
      .zip(click.on.as_ref())
      .map(|(tree, on)| on.pick(tree, true))
      .transpose()?;
   let (x, y) = match (picked, click.x, click.y) {
      (Some((_, node, _)), x, y) => {
         node
            .x
            .checked_add(x.unwrap_or(node.w / 2))
            .zip(node.y.checked_add(y.unwrap_or(node.h / 2)))
            .ok_or("x and y are too far from the element")?
      },
      (None, Some(x), Some(y)) => (x, y),
      _ => return Err("click takes on, or x and y".to_owned()),
   };
   if click.hover {
      input::hover(x, y)?;
   } else {
      input::click(x, y, button, click.count, held(&click.mods))?;
   }
   Ok(remote::ok_json(&Hit {
      x,
      y,
      element: picked.map(|(_, node, _)| node),
      matched: picked.map(|(_, _, matched)| matched),
   }))
}

/// A modifier key, with the names macOS gives them too.
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Held {
   Shift,
   #[serde(alias = "control", alias = "command")]
   Ctrl,
   #[serde(alias = "option")]
   Alt,
}

fn held(mods: &[Held]) -> u8 {
   mods.iter().fold(0, |bits, key| {
      bits
         | match key {
            Held::Shift => modifier::SHIFT,
            Held::Ctrl => modifier::CONTROL,
            Held::Alt => modifier::ALT,
         }
   })
}

/// One input for `POST /ui/input`, in client pixels.
#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Input {
   Click {
      x:     i32,
      y:     i32,
      #[serde(default)]
      count: u8,
      #[serde(default)]
      right: bool,
      #[serde(default)]
      mods:  Vec<Held>,
   },
   Move {
      x: i32,
      y: i32,
   },
   Drag {
      from: (i32, i32),
      to:   (i32, i32),
      #[serde(default)]
      ms:   u16,
   },
   Scroll {
      x:  i32,
      y:  i32,
      #[serde(default)]
      dx: i32,
      #[serde(default)]
      dy: i32,
   },
   Text {
      text: String,
   },
   Key {
      key:  String,
      #[serde(default)]
      mods: Vec<Held>,
   },
}

/// When input last came in over the debug shell.
static DRIVEN: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether the debug shell is typing or clicking right now, so its window
/// counts as the active one though it stays behind the others.
pub fn driving() -> bool {
   const HOLDS: Duration = Duration::from_secs(5);
   DRIVEN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .is_some_and(|at| at.elapsed() < HOLDS)
}

fn send(input: Input) -> Result<Reply, String> {
   #[derive(serde::Serialize)]
   struct Sent {
      sent: bool,
   }
   match input {
      Input::Click {
         x,
         y,
         count,
         right,
         mods,
      } => {
         let button = if right { Button::Right } else { Button::Left };
         input::click(x, y, button, count, held(&mods))
      },
      Input::Move { x, y } => input::hover(x, y),
      Input::Drag { from, to, ms } => {
         input::drag(
            from,
            to,
            Duration::from_millis(if ms == 0 { 400 } else { ms.into() }),
         )
      },
      Input::Scroll { x, y, dx, dy } => input::scroll(x, y, dx, dy),
      Input::Text { text } => input::type_text(&text),
      Input::Key { key, mods } => {
         let (code, own) = input::key(&key).ok_or_else(|| format!("no key is called {key:?}"))?;
         input::press(code, own | held(&mods))
      },
   }?;
   Ok(remote::ok_json(&Sent { sent: true }))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Press {
   on:    Query,
   #[serde(default)]
   how:   tree::Action,
   #[serde(default)]
   value: String,
}

/// `POST /ui/press`: acts on an element as a screen reader does, with no
/// pointer involved, so one that is scrolled away can be pressed too.
fn press(press: &Press) -> Result<Reply, String> {
   let tree = Tree::read()?;
   let (index, node, matched) = press.on.pick(&tree, false)?;
   let _behind = crate::quiet::Behind::window(phoenix_ui_desktop::input::window());
   tree.act(index, press.how, &press.value)?;
   Ok(remote::ok_json(&Hit {
      x:       node.x,
      y:       node.y,
      element: Some(node),
      matched: Some(matched),
   }))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Wait {
   on:   Query,
   /// Waits until nothing matches.
   #[serde(default)]
   gone: bool,
   #[serde(default)]
   ms:   u32,
}

/// `POST /ui/wait`: until an element shows up, or is gone.
fn wait(wait: &Wait) -> Result<Reply, String> {
   #[derive(serde::Serialize)]
   struct Waited<'tree> {
      ms:      u128,
      #[serde(skip_serializing_if = "Option::is_none")]
      element: Option<&'tree Node>,
   }
   if wait.on.is_empty() {
      return Err("say which element: match, name, role, id or at".to_owned());
   }
   let limit = Duration::from_millis(if wait.ms == 0 {
      5000
   } else {
      wait.ms.min(60_000).into()
   });
   let started = Instant::now();
   loop {
      let tree = Tree::read()?;
      let found = wait.on.pick(&tree, true).ok().map(|(_, node, _)| node);
      if found.is_some() != wait.gone {
         return Ok(remote::ok_json(&Waited {
            ms:      started.elapsed().as_millis(),
            element: found,
         }));
      }
      if started.elapsed() > limit {
         let state = if wait.gone {
            "still there"
         } else {
            "not there"
         };
         return Ok(remote::err(
            "408 Request Timeout",
            &format!("{state} after {limit:?}"),
         ));
      }
      std::thread::sleep(Duration::from_millis(50));
   }
}

/// `GET /ui/screen`: the window's last frame, whole or cut to a rectangle or
/// an element, and smaller when `scale` is under 1.
fn screen(query: &str) -> Result<Reply, String> {
   let holes = remote::query_param(query, "holes").is_some_and(|value| value == "1");
   let wanted = Query::parse(query)?;
   let clip = if wanted.is_empty() {
      remote::query_param(query, "clip")
         .map(|raw| numbers::<4>(&raw).ok_or_else(|| "clip takes x,y,w,h".to_owned()))
         .transpose()?
   } else {
      let tree = Tree::read()?;
      let (_, node, _) = wanted.pick(&tree, true)?;
      Some([node.x, node.y, node.w, node.h])
   };
   let scale = remote::query_param(query, "scale")
      .map(|raw| {
         raw.parse::<f32>()
            .ok()
            .filter(|scale| (0.05..=1.0).contains(scale))
            .ok_or_else(|| "scale takes 0.05 to 1".to_owned())
      })
      .transpose()?
      .unwrap_or(1.0);
   let mut picture = crate::grab_rgba(holes)?;
   if let Some(clip) = clip {
      picture =
         picture::cut(&picture, clip).ok_or_else(|| "the clip is outside the window".to_owned())?;
   }
   if scale < 1.0 {
      picture = picture::shrink(&picture, scale).ok_or("the window has no pixels")?;
   }
   let (width, height, rgba) = picture;
   let png = phoenix_themes::decode::encode_png(width, height, &rgba)?;
   Ok(("200 OK", "image/png", png))
}

#[cfg(test)]
mod tests {
   use super::*;

   fn node(name: &str, x: i32) -> Node {
      Node {
         name: name.to_owned(),
         role: "Button",
         x,
         w: 10,
         h: 10,
         ..Node::default()
      }
   }

   #[test]
   fn queries_need_every_field() {
      let query = Query::parse("match=SEND&role=button&at=5,5").unwrap();
      assert!(query.takes(&node("Send Message", 0)));
      assert!(!query.takes(&node("Send Message", 6)));
      assert!(!query.takes(&node("Cancel", 0)));
      assert!(Query::parse("at=5").is_err());
      assert!(Query::parse("limit=3").unwrap().is_empty());
      assert_eq!(Query::parse("nth=2").unwrap().nth, 2);
      assert!(Query::parse("nth=two").is_err());
      assert!(count("limit=-1", "limit").is_err());
      assert_eq!(count("limit=", "limit"), Ok(None));
   }

   #[test]
   fn reads_input_bodies() {
      let body = br#"{"kind":"key","key":"k","mods":["ctrl","option"]}"#;
      let Input::Key { key, mods } = parsed(body).unwrap() else {
         panic!("not a key")
      };
      assert_eq!(
         (key.as_str(), held(&mods)),
         ("k", modifier::CONTROL | modifier::ALT)
      );
   }
}
