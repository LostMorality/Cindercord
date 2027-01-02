//! The editor on the settings page: a preview, the three emoji with a picker
//! under them, the animation, the word, and the buttons that save them.

use std::{
   cell::RefCell,
   mem,
};

use sunbird_sdk::{
   Surface,
   WindowOp,
};

use crate::{
   ANIMATIONS,
   Emoji,
   Style,
   WORDS,
   emojis,
   exports::sunbird::plugin::ui_handler::Event,
   save,
   sunbird::plugin::{
      host::{
         current_user,
         now,
      },
      log::{
         Level,
         write,
      },
      surfaces::call,
      ui::{
         Align,
         BoxHover,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Image,
         Input,
         InputStyle,
         Justify,
         Label,
         Motion,
         MotionKind,
         Mounted,
         Node,
         Scroll,
         UiError,
         mount,
         open_page,
      },
   },
};

const TITLE: &str = "Custom Typing Indicator";
/// The 7 words Discord's FAQ lists.
const ANNOUNCED: std::ops::RangeInclusive<usize> = 1..=7;

const NO_NITRO: &str = "Discord only saves this with full Nitro (not Nitro Basic). You can still \
                        try out styles here.";
const ABOUT: &str = "This is how others see you. You never see your own while typing.";
const STILL: &str = " Reduced Motion is on, so the preview stays still.";
const UNANNOUNCED: &str = "Discord hasn't announced the last 5 words yet, so some phones may not \
                           show them.";
const SAVED: &str = "Saved to your account. People on Discord's phone app, and desktop users with \
                     this plugin, see it when you're the only one typing.";
const REMOVED: &str = "Removed. You're back to the normal typing dots.";
const NOT_REMOVED: &str =
   "Discord didn't remove it. Your style is still on your account, so try again later.";
const NEEDS_NITRO: &str = "Discord didn't save it. This needs full Nitro (not Nitro Basic).";
const NOT_SAVED: &str = "Discord didn't save it. Your account may not have this yet, or the \
                         plugin needs a newer app version.";

const PAGE: u32 = 0;
const PLAIN: u32 = 1;
const SEARCH: u32 = 2;
const APPLY: u32 = 3;
const SURPRISE: u32 = 4;
const RESET: u32 = 5;
const REMOVE: u32 = 6;
const SLOTS: u32 = 10;
const ANIMATED: u32 = 20;
const WORDED: u32 = 40;
/// From here on, a tag is a place in the picker.
const CELLS: u32 = 100;

const BOX: BoxStyle = BoxStyle {
   row:          false,
   gap:          0,
   align:        Align::Stretch,
   justify:      Justify::Start,
   wrap:         false,
   fill:         false,
   width:        None,
   min_width:    None,
   max_width:    None,
   height:       None,
   padding:      (0, 0),
   margin:       (0, 0),
   background:   None,
   border:       None,
   border_width: 0,
   radius:       0,
   opacity:      1.0,
   hover:        None,
   pressable:    false,
};
const COLUMN: BoxStyle = BoxStyle {
   gap: 10,
   fill: true,
   ..BOX
};
const ROW: BoxStyle = BoxStyle {
   row: true,
   align: Align::Center,
   ..BOX
};

/// The account in front.
#[derive(Clone)]
pub struct Me {
   pub id:    u64,
   pub name:  String,
   pub nitro: bool,
   pub saved: Option<Style>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Busy {
   Saving,
   Removing,
}

/// A part of the editor drawn anew as a whole.
struct Part {
   root:  Node,
   drawn: Vec<Node>,
}

impl Part {
   fn new(root: &Node) -> Result<Self, UiError> {
      let part = Node::create_box(PLAIN, &COLUMN)?;
      root.insert(&part, None);
      Ok(Self {
         root:  part,
         drawn: Vec::new(),
      })
   }

   fn fill(&mut self, nodes: Vec<Node>) {
      for node in self.drawn.drain(..) {
         self.root.remove(&node);
      }
      for node in &nodes {
         self.root.insert(node, None);
      }
      self.drawn = nodes;
   }
}

struct View {
   _mounted: Mounted,
   head:     Part,
   grid:     Part,
   rest:     Part,
}

#[derive(Default)]
struct State {
   view:   Option<View>,
   /// Every account signed in here.
   all:    Vec<Me>,
   draft:  Style,
   slot:   usize,
   busy:   Option<Busy>,
   /// What came of the last save, and whether it is good news.
   status: Option<(bool, String)>,
   query:  String,
   /// What the picker shows.
   found:  Vec<Emoji>,
   /// Whether Reduced Motion is on.
   still:  bool,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(PLAIN, &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
}

fn button(tag: u32, label: &str, style: ButtonStyle, disabled: bool) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled,
      }),
   )
}

/// How the emoji at `at` of the preview moves in Discord's `animation`.
fn motion(animation: usize, at: u32) -> Option<Motion> {
   let (kind, frames, around): (_, &[(f32, f32)], _) = match *ANIMATIONS.get(animation)? {
      "Pulse" => {
         (
            MotionKind::Scale,
            &[(0.0, 1.0), (0.3, 1.25), (0.6, 1.0), (1.0, 1.0)],
            (0.5, 0.5),
         )
      },
      "Ring" => {
         (
            MotionKind::Rotate,
            &[
               (0.0, 0.0),
               (0.1, 16.0),
               (0.2, -14.0),
               (0.3, 10.0),
               (0.4, -6.0),
               (0.5, 0.0),
               (1.0, 0.0),
            ],
            (0.5, 0.15),
         )
      },
      "Wave" => {
         (
            MotionKind::ShiftY,
            &[(0.0, 0.0), (0.3, -3.0), (0.6, 0.0), (1.0, 0.0)],
            (0.5, 0.5),
         )
      },
      _ => return None,
   };
   Some(Motion {
      kind,
      frames: frames.to_vec(),
      ms: 1200,
      delay_ms: at * 150,
      around,
   })
}

fn picture(emoji: &Emoji, size: u32, still: bool) -> Result<Node, UiError> {
   match emoji {
      Emoji::Custom(id, animated) => {
         let kind = if *animated && !still && emojis::animate() { "gif" } else { "webp" };
         Node::create(
            PLAIN,
            &Component::Image(Image {
               url:    format!("https://cdn.discordapp.com/emojis/{id}.{kind}?size=48"),
               width:  size,
               height: size,
            }),
         )
      },
      Emoji::Unicode(name) => label(name, size * 17 / 20, 400, "text-default"),
   }
}

fn in_row(style: &BoxStyle, nodes: Vec<Node>) -> Result<Node, UiError> {
   let row = Node::create_box(PLAIN, style)?;
   for node in &nodes {
      row.insert(node, None);
   }
   Ok(row)
}

/// One button for each of `names`, the one at `picked` filled.
fn choices(
   tag: u32,
   names: impl Iterator<Item = String>,
   picked: usize,
   locked: bool,
) -> Result<Node, UiError> {
   let buttons = (tag..)
      .zip(names)
      .enumerate()
      .map(|(at, (tag, name))| {
         let style = if at == picked {
            ButtonStyle::Primary
         } else {
            ButtonStyle::Secondary
         };
         button(tag, &name, style, locked)
      })
      .collect::<Result<Vec<_>, _>>()?;
   in_row(
      &BoxStyle {
         gap: 6,
         wrap: true,
         fill: true,
         ..ROW
      },
      buttons,
   )
}

impl State {
   fn me(&self) -> Option<&Me> {
      let id = current_user();
      self.all.iter().find(|me| Some(me.id) == id)
   }

   fn saved(&self) -> Option<Style> {
      self.me().and_then(|me| me.saved.clone())
   }

   fn head(&self) -> Result<Vec<Node>, UiError> {
      let me = self.me();
      let mut nodes = Vec::new();
      if !me.is_some_and(|me| me.nitro) {
         nodes.push(label(NO_NITRO, 14, 400, "text-feedback-critical")?);
      }
      let shown = if self.draft.emojis.len() == 3 {
         let emojis = self
            .draft
            .emojis
            .iter()
            .zip(0..)
            .map(|(emoji, at)| {
               let shown = picture(emoji, 20, self.still)?;
               // A host that can't move it shows it still.
               let _ = shown.set_motion(motion(self.draft.animation, at).as_ref());
               Ok(shown)
            })
            .collect::<Result<Vec<_>, _>>()?;
         in_row(&BoxStyle { gap: 1, ..ROW }, emojis)?
      } else {
         let dot = || {
            Node::create_box(PLAIN, &BoxStyle {
               width: Some(6),
               height: Some(6),
               radius: 3,
               background: Some("text-default".to_owned()),
               opacity: 0.6,
               ..BOX
            })
         };
         in_row(
            &BoxStyle {
               gap: 3,
               padding: (2, 0),
               ..ROW
            },
            vec![dot()?, dot()?, dot()?],
         )?
      };
      let text = in_row(&BoxStyle { gap: 4, ..ROW }, vec![
         label(
            me.map_or("You", |me| me.name.as_str()),
            14,
            700,
            "text-default",
         )?,
         label(
            &format!("is {}…", WORDS[self.draft.word]),
            14,
            400,
            "text-default",
         )?,
      ])?;
      nodes.push(in_row(
         &BoxStyle {
            gap: 6,
            fill: true,
            padding: (12, 10),
            radius: 8,
            background: Some("background-mod-subtle".to_owned()),
            ..ROW
         },
         vec![shown, text],
      )?);
      let about = if self.still {
         format!("{ABOUT}{STILL}")
      } else {
         ABOUT.to_owned()
      };
      nodes.push(label(&about, 12, 400, "text-muted")?);
      nodes.push(label("Emoji", 14, 600, "text-default")?);
      let slots = (SLOTS..)
         .zip(0..3)
         .map(|(tag, at)| self.slot(tag, at))
         .collect::<Result<Vec<_>, _>>()?;
      nodes.push(in_row(&BoxStyle { gap: 6, ..ROW }, slots)?);
      Ok(nodes)
   }

   fn slot(&self, tag: u32, at: usize) -> Result<Node, UiError> {
      let (fill, color) = if at == self.slot {
         ("background-brand", "white")
      } else {
         ("background-mod-normal", "text-default")
      };
      let node = Node::create_box(tag, &BoxStyle {
         min_width: Some(44),
         height: Some(40),
         justify: Justify::Center,
         radius: 8,
         background: Some(fill.to_owned()),
         opacity: if self.busy.is_some() { 0.5 } else { 1.0 },
         pressable: self.busy.is_none(),
         ..ROW
      })?;
      let inside = match self.draft.emojis.get(at) {
         Some(emoji) => picture(emoji, 24, self.still)?,
         None => label("+", 14, 500, color)?,
      };
      node.insert(&inside, None);
      Ok(node)
   }

   fn grid(&self) -> Result<Vec<Node>, UiError> {
      let locked = self.busy.is_some();
      let cells = if self.found.is_empty() {
         vec![label("No emoji found.", 14, 400, "text-muted")?]
      } else {
         (CELLS..)
            .zip(&self.found)
            .map(|(tag, emoji)| {
               let cell = Node::create_box(tag, &BoxStyle {
                  width: Some(36),
                  height: Some(36),
                  justify: Justify::Center,
                  radius: 6,
                  opacity: if locked { 0.5 } else { 1.0 },
                  hover: (!locked).then(|| {
                     BoxHover {
                        background: Some("background-mod-strong".to_owned()),
                        border:     None,
                        opacity:    1.0,
                     }
                  }),
                  pressable: !locked,
                  ..ROW
               })?;
               cell.insert(&picture(emoji, 28, self.still)?, None);
               let _ = cell.set_tooltip(Some(&emojis::label(emoji)));
               Ok(cell)
            })
            .collect::<Result<Vec<_>, _>>()?
      };
      let grid = in_row(
         &BoxStyle {
            gap: 2,
            wrap: true,
            fill: true,
            padding: (4, 4),
            radius: 8,
            background: Some("background-mod-subtle".to_owned()),
            ..ROW
         },
         cells,
      )?;
      let scroll = Node::create(
         PLAIN,
         &Component::Scroll(Scroll {
            max_height: Some(200),
            columns:    1,
         }),
      )?;
      scroll.insert(&grid, None);
      Ok(vec![scroll])
   }

   fn rest(&self) -> Result<Vec<Node>, UiError> {
      let locked = self.busy.is_some();
      let saved = self.saved();
      let complete = self.draft.emojis.len() == 3;
      let dirty = self.draft.kept() != saved;
      let mut nodes = vec![
         label("Animation", 14, 600, "text-default")?,
         choices(
            ANIMATED,
            ANIMATIONS.iter().map(|&name| name.to_owned()),
            self.draft.animation,
            locked,
         )?,
         label("Text", 14, 600, "text-default")?,
         choices(
            WORDED,
            WORDS.iter().map(|word| format!("is {word}…")),
            self.draft.word,
            locked,
         )?,
         label(UNANNOUNCED, 12, 400, "text-muted")?,
      ];
      let apply = if self.busy == Some(Busy::Saving) {
         "Saving…"
      } else {
         "Apply"
      };
      let remove = if self.busy == Some(Busy::Removing) {
         "Removing…"
      } else {
         "Remove"
      };
      nodes.push(in_row(
         &BoxStyle {
            gap: 6,
            wrap: true,
            fill: true,
            ..ROW
         },
         vec![
            button(
               APPLY,
               apply,
               ButtonStyle::Primary,
               locked || !complete || !dirty,
            )?,
            button(SURPRISE, "Surprise me", ButtonStyle::Secondary, locked)?,
            button(RESET, "Reset", ButtonStyle::Secondary, locked || !dirty)?,
            button(
               REMOVE,
               remove,
               ButtonStyle::Danger,
               locked || saved.is_none(),
            )?,
         ],
      )?);
      if !complete {
         nodes.push(label("Pick 3 emoji to apply.", 12, 400, "text-muted")?);
      }
      if let Some((good, text)) = &self.status {
         let color = if *good {
            "text-default"
         } else {
            "text-feedback-critical"
         };
         nodes.push(label(text, 14, 400, color)?);
      }
      Ok(nodes)
   }

   fn draw(&mut self) -> Result<(), UiError> {
      if self.view.is_none() {
         return Ok(());
      }
      let (head, rest) = (self.head()?, self.rest()?);
      if let Some(view) = &mut self.view {
         view.head.fill(head);
         view.rest.fill(rest);
      }
      Ok(())
   }

   fn draw_grid(&mut self) -> Result<(), UiError> {
      if self.view.is_none() {
         return Ok(());
      }
      let grid = self.grid()?;
      if let Some(view) = &mut self.view {
         view.grid.fill(grid);
      }
      Ok(())
   }

   /// Changes the draft, which what was said of the last save is not about.
   fn edit(&mut self, change: impl FnOnce(&mut Style)) {
      self.status = None;
      change(&mut self.draft);
   }

   /// Puts `emoji` in the picked slot. The first one fills every empty slot,
   /// like the phone app.
   fn pick(&mut self, emoji: &Emoji) {
      let slot = self.slot;
      self.edit(|draft| {
         draft.emojis = (0..3)
            .map(|at| {
               draft
                  .emojis
                  .get(at)
                  .filter(|_| at != slot)
                  .unwrap_or(emoji)
                  .clone()
            })
            .collect();
      });
      self.slot = (slot + 1) % 3;
   }

   fn surprise(&mut self) {
      let pool = emojis::surprises();
      let mut seed = now() | 1;
      let mut next = |count: usize| {
         seed ^= seed << 13;
         seed ^= seed >> 7;
         seed ^= seed << 17;
         usize::try_from(seed % count as u64).unwrap_or_default()
      };
      let mut picked = Vec::<Emoji>::with_capacity(3);
      for _ in 0..200 {
         if picked.len() == 3 || pool.is_empty() {
            break;
         }
         let emoji = &pool[next(pool.len())];
         if !picked.contains(emoji) {
            picked.push(emoji.clone());
         }
      }
      let animation = 1 + next(ANIMATIONS.len() - 1);
      let word = ANNOUNCED.start() + next(ANNOUNCED.count());
      self.edit(|draft| {
         *draft = Style {
            emojis: picked,
            animation,
            word,
         };
      });
   }
}

fn told(drawn: Result<(), UiError>) {
   if let Err(err) = drawn {
      write(Level::Warn, &format!("drawing the editor: {}", err.name()));
   }
}

fn draw() {
   told(STATE.with_borrow_mut(State::draw));
}

/// Drops the draft for the style of the account now in front.
pub fn start_over() {
   STATE.with_borrow_mut(|state| {
      state.draft = state.saved().unwrap_or_default();
      state.slot = 0;
      state.status = None;
   });
   draw();
}

/// Draws everything again, once how emoji look has changed.
pub fn draw_all() {
   draw();
   draw_emojis();
}

/// Asks whether Reduced Motion is on, and draws anew when that changed.
pub fn look_at_motion() {
   let still = call(Surface::Window.name(), WindowOp::ReducedMotion.name(), "{}")
      .is_ok_and(|answer| answer == "true");
   let changed = STATE.with_borrow_mut(|state| mem::replace(&mut state.still, still) != still);
   if changed {
      draw_all();
   }
}

/// Fills the picker anew.
pub fn draw_emojis() {
   told(STATE.with_borrow_mut(|state| {
      state.found = emojis::found(&state.query);
      state.draw_grid()
   }));
}

pub fn knows(user: Option<u64>) -> bool {
   STATE.with_borrow(|state| state.all.iter().any(|me| Some(me.id) == user))
}

/// Takes what Discord says of an account, whose style an untouched draft
/// follows.
pub fn signed_in(me: Me) {
   STATE.with_borrow_mut(|state| {
      if state.draft.kept() == state.saved() && Some(me.id) == current_user() {
         state.draft = me.saved.clone().unwrap_or_default();
      }
      state.all.retain(|known| known.id != me.id);
      state.all.push(me);
   });
   draw();
}

fn put(show: impl FnOnce(&Node) -> Result<Mounted, UiError>) -> Result<(), UiError> {
   let root = Node::create_box(PAGE, &COLUMN)?;
   let head = Part::new(&root)?;
   let picker = Node::create_box(PLAIN, &BoxStyle { gap: 6, ..COLUMN })?;
   let query = STATE.with_borrow(|state| state.query.clone());
   picker.insert(
      &Node::create(
         SEARCH,
         &Component::Input(Input {
            initial:     query,
            placeholder: "Search emoji, or type one in".to_owned(),
            style:       InputStyle::Plain,
            multiline:   false,
         }),
      )?,
      None,
   );
   let grid = Part::new(&picker)?;
   root.insert(&picker, None);
   let rest = Part::new(&root)?;
   let mounted = show(&root)?;
   STATE.with_borrow_mut(|state| {
      state.view = Some(View {
         _mounted: mounted,
         head,
         grid,
         rest,
      });
   });
   look_at_motion();
   draw();
   draw_emojis();
   Ok(())
}

/// Puts the editor on the settings page in place of the notice `key`.
pub fn embed(key: &str) -> Result<(), UiError> {
   put(|root| mount(&format!("settings-page:{key}"), root))
}

/// The editor as a page of its own, where a settings page takes none.
pub fn open() {
   told(put(|root| open_page(TITLE, root)));
}

async fn apply(style: Option<Style>) {
   let user = current_user();
   let started = STATE.with_borrow_mut(|state| {
      if state.busy.is_some() {
         return false;
      }
      state.busy = Some(if style.is_some() {
         Busy::Saving
      } else {
         Busy::Removing
      });
      state.status = None;
      true
   });
   if !started {
      return;
   }
   draw();
   told(STATE.with_borrow_mut(State::draw_grid));
   let result = save(style.as_ref()).await;
   STATE.with_borrow_mut(|state| {
      state.busy = None;
      let nitro = state.me().is_some_and(|me| me.nitro);
      let kept = result == Ok(true);
      if kept && let Some(me) = state.all.iter_mut().find(|me| Some(me.id) == user) {
         me.saved.clone_from(&style);
      }
      // The draft and the status are by now those of another account.
      if current_user() != user {
         return;
      }
      if kept && style.is_none() {
         state.draft = Style::default();
         state.slot = 0;
      }
      let text = match (result, &style) {
         (Err(why), _) => why,
         (Ok(true), Some(_)) => SAVED.to_owned(),
         (Ok(true), None) => REMOVED.to_owned(),
         (Ok(false), None) => NOT_REMOVED.to_owned(),
         (Ok(false), Some(_)) => if nitro { NOT_SAVED } else { NEEDS_NITRO }.to_owned(),
      };
      state.status = Some((kept, text));
   });
   draw();
   told(STATE.with_borrow_mut(State::draw_grid));
}

pub async fn event(tag: u32, event: Event) {
   match (tag, event) {
      (PAGE, Event::Dismissed) => {
         drop(STATE.with_borrow_mut(|state| state.view.take()));
      },
      (SEARCH, Event::Input(query) | Event::Submit(query)) => {
         STATE.with_borrow_mut(|state| state.query = query);
         draw_emojis();
      },
      (_, Event::Press) => pressed(tag).await,
      _ => {},
   }
}

async fn pressed(tag: u32) {
   if STATE.with_borrow(|state| state.busy.is_some()) {
      return;
   }
   let at = |first: u32| usize::try_from(tag.checked_sub(first)?).ok();
   match tag {
      APPLY => {
         let draft = STATE.with_borrow(|state| state.draft.clone());
         if draft.emojis.len() == 3 {
            apply(Some(draft)).await;
         }
         return;
      },
      REMOVE => {
         apply(None).await;
         return;
      },
      _ => {},
   }
   STATE.with_borrow_mut(|state| {
      if tag == SURPRISE {
         state.surprise();
      } else if tag == RESET {
         let saved = state.saved().unwrap_or_default();
         state.edit(|draft| *draft = saved);
      } else if let Some(at) = at(CELLS) {
         if let Some(emoji) = state.found.get(at).cloned() {
            state.pick(&emoji);
         }
      } else if let Some(word) = at(WORDED).filter(|&word| word < WORDS.len()) {
         state.edit(|draft| draft.word = word);
      } else if let Some(animation) = at(ANIMATED).filter(|&at| at < ANIMATIONS.len()) {
         state.edit(|draft| draft.animation = animation);
      } else if let Some(slot) = at(SLOTS).filter(|&slot| slot < 3) {
         state.slot = slot;
      }
   });
   draw();
}
