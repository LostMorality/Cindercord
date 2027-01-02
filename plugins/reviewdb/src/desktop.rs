//! Desktop shows reviews in a dialog of pages, as the original does.
//! Keep only the visible page mounted, including while a choice covers it.
use sunbird::plugin::{
   types::Icon,
   ui::{
      BoxHover,
      Dialog,
      DialogSize,
      MarkupLook,
      Scroll,
      open_dialog,
   },
};

use super::*;

/// The original's own icons.
const REPORT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M20,6.002H14V3.002C14,2.45 13.553,2.002 13,2.002H4C3.447,2.002 3,2.45 3,3.002V22.002H5V14.002H10.586L8.293,16.295C8.007,16.581 7.922,17.011 8.076,17.385C8.23,17.759 8.596,18.002 9,18.002H20C20.553,18.002 21,17.554 21,17.002V7.002C21,6.45 20.553,6.002 20,6.002Z"/></svg>"#;
const BLOCK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960"><path d="M480-80q-83 0-156-31.5T197-197q-54-54-85.5-127T80-480q0-83 31.5-156T197-763q54-54 127-85.5T480-880q83 0 156 31.5T763-763q54 54 85.5 127T880-480q0 83-31.5 156T763-197q-54 54-127 85.5T480-80Zm0-80q54 0 104-17.5t92-50.5L228-676q-33 42-50.5 92T160-480q0 134 93 227t227 93Zm252-124q33-42 50.5-92T800-480q0-134-93-227t-227-93q-54 0-104 17.5T284-732l448 448Z"/></svg>"#;
const UNBLOCK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960"><path d="M480-80q-83 0-156-31.5T197-197q-54-54-85.5-127T80-480q0-83 31.5-156T197-763q54-54 127-85.5T480-880q83 0 156 31.5T763-763q54 54 85.5 127T880-480q0 83-31.5 156T763-197q-54 54-127 85.5T480-80Zm0-80q134 0 227-93t93-227q0-134-93-227t-227-93q-134 0-227 93t-93 227q0 134 93 227t227 93Zm0-320Z"/></svg>"#;
const DELETE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M15 3.999V2H9V3.999H3V5.999H21V3.999H15Z"/><path d="M5 6.99902V18.999C5 20.101 5.897 20.999 7 20.999H17C18.103 20.999 19 20.101 19 18.999V6.99902H5ZM11 17H9V11H11V17ZM15 17H13V11H15V17Z"/></svg>"#;
const UP: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12"><path fill="none" d="M3 7.5 6 4.5l3 3" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.8"/></svg>"#;
const DOWN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12"><path fill="none" d="M3 4.5 6 7.5l3-3" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.8"/></svg>"#;
const AVATAR: u32 = 40;
const BADGE: u32 = 22;
/// The side of a row on the list of blocked users.
const BLOCKED_AVATAR: u32 = 32;
/// How many characters of a review show before the rest is asked for.
const SHORT: usize = 200;
const PLAIN: BoxStyle = BoxStyle {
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

struct View {
   user:     u64,
   tag:      u32,
   total:    u32,
   root:     Node,
   body:     Node,
   _footer:  Node,
   _mounted: Mounted,
}

/// A review's score and arrows on screen.
struct Votes {
   score: Node,
   up:    Node,
   down:  Node,
}

/// A long review on screen, with what shows until the rest is asked for.
struct Long {
   holder: Node,
   cut:    Vec<Node>,
   text:   String,
}

/// The dialog of who is blocked, with the row of each.
struct Blocked {
   tag:      u32,
   tags:     Range<u32>,
   list:     Node,
   rows:     HashMap<String, Node>,
   _footer:  Node,
   _mounted: Mounted,
}

thread_local! {
   static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
   static VOTES: RefCell<HashMap<u64, Votes>> = RefCell::default();
   static LONG: RefCell<HashMap<u64, Long>> = RefCell::default();
   /// The long reviews opened in the dialog showing.
   static EXPANDED: RefCell<HashSet<u64>> = RefCell::default();
   static BLOCKED_USERS: RefCell<Option<Blocked>> = const { RefCell::new(None) };
   static UNBLOCKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn make(component: &Component) -> Result<Node, String> {
   Node::create(next_tag(), component).map_err(|err| err.name().to_owned())
}

fn line(gap: Space, align: Align) -> Result<Node, String> {
   make(&Component::Row(stack(gap, align)))
}

fn group(gap: Space, align: Align) -> Result<Node, String> {
   make(&Component::Column(stack(gap, align)))
}

fn count(known: &Known) -> u32 {
   known.page.as_ref().map_or(0, |page| {
      page.review_count.unwrap_or_else(|| {
         known
            .offset
            .saturating_add(page.reviews.iter().filter(|r| can_vote(r)).count() as u32)
      })
   })
}

fn boxed(tag: u32, style: &BoxStyle) -> Result<Node, String> {
   Node::create_box(tag, style).map_err(|err| err.name().to_owned())
}

fn words(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, String> {
   Node::create_label(next_tag(), &look(text, size, weight, color))
      .map_err(|err| err.name().to_owned())
}

fn look(text: &str, size: u32, weight: u32, color: &str) -> Label {
   Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   }
}

/// `inner` in a box that does `action` when pressed.
fn pressable(action: Action, inner: &Node) -> Result<Node, String> {
   let press = boxed(register(action), &BoxStyle {
      row: true,
      align: Align::Center,
      pressable: true,
      ..PLAIN
   })?;
   press.insert(inner, None);
   Ok(press)
}

/// `sender`'s picture, or Discord's own for them.
fn picture(sender: &Sender, size: u32) -> Option<Node> {
   let fallback = format!(
      "https://cdn.discordapp.com/embed/avatars/{}.png",
      (sender.discord_id.parse::<u64>().unwrap_or_default() >> 22) % 6
   );
   sender
      .profile_photo
      .as_deref()
      .filter(|url| !url.is_empty())
      .into_iter()
      .chain([fallback.as_str()])
      .find_map(|url| Node::create_avatar(next_tag(), url, size).ok())
}

/// Whose reviews are open.
pub(super) fn showing() -> Option<u64> {
   VIEW.with_borrow(|view| view.as_ref().map(|view| view.user))
}

/// Closes the reviews.
pub(super) fn close() {
   let tag = VIEW.with_borrow(|view| view.as_ref().map(|view| view.tag));
   if let Some(tag) = tag {
      dismiss(tag);
   }
}

pub(super) fn close_blocks(tag: Option<u32>) {
   BLOCKED_USERS.with_borrow_mut(|view| {
      if view
         .as_ref()
         .is_some_and(|view| tag.is_none_or(|tag| view.tag == tag))
         && let Some(old) = view.take()
      {
         revoke(&old.tags);
      }
   });
}

/// Lists `users`, each with a button to unblock them, or says `empty`.
pub(super) fn show_blocks(users: &[Sender], empty: &str) -> Result<(), String> {
   close_blocks(None);
   let first = NEXT_TAG.with_borrow(|tag| *tag);
   let tag = next_tag();
   let root = Node::create(tag, &Component::Column(stack(Space::None, Align::Stretch)))
      .map_err(|err| err.name().to_owned())?;
   let list = boxed(next_tag(), &BoxStyle {
      fill: true,
      gap: 12,
      ..PLAIN
   })?;
   if users.is_empty() {
      list.insert(&words(empty, 16, 400, "text-default")?, None);
   }
   let mut rows = HashMap::new();
   for user in users {
      let row = boxed(next_tag(), &BoxStyle {
         row: true,
         fill: true,
         gap: 8,
         align: Align::Center,
         justify: Justify::Between,
         ..PLAIN
      })?;
      let who = boxed(next_tag(), &BoxStyle {
         row: true,
         gap: 8,
         align: Align::Center,
         ..PLAIN
      })?;
      if let Some(avatar) = picture(user, BLOCKED_AVATAR) {
         who.insert(&avatar, None);
      }
      who.insert(&words(&user.username, 16, 400, "text-default")?, None);
      row.insert(&who, None);
      let unblock = icon(
         "Unblock user",
         Icon::Svg(BLOCK.to_owned()),
         Action::Unblock(user.discord_id.clone()),
         true,
         false,
      )?;
      let _ = unblock.set_active_color(Some(ERROR_COLOR));
      row.insert(&unblock, None);
      list.insert(&row, None);
      rows.insert(user.discord_id.clone(), row);
   }
   let scroll = make(&Component::Scroll(Scroll {
      max_height: Some(560),
      columns:    1,
   }))?;
   scroll.insert(&list, None);
   root.insert(&scroll, None);
   let footer = line(Space::Sm, Align::Center)?;
   let mounted = open_dialog(
      &Dialog {
         title:    "Blocked Users".to_owned(),
         subtitle: None,
         size:     DialogSize::Medium,
      },
      &root,
      Some(&footer),
   )
   .map_err(|err| err.name().to_owned())?;
   BLOCKED_USERS.set(Some(Blocked {
      tag,
      tags: first..NEXT_TAG.with_borrow(|tag| *tag),
      list,
      rows,
      _footer: footer,
      _mounted: mounted,
   }));
   Ok(())
}

/// Unblocks who has `id`, one at a time, and takes their row off the list.
pub(super) async fn unblock(id: &str) {
   if UNBLOCKING.replace(true) {
      return;
   }
   let done = patch_block("unblock", id).await;
   UNBLOCKING.set(false);
   if done {
      BLOCKED_USERS.with_borrow_mut(|view| {
         if let Some(view) = view
            && let Some(row) = view.rows.remove(id)
         {
            view.list.remove(&row);
         }
      });
   }
}

/// Shows all of the long review `id`.
pub(super) fn expand(id: u64) {
   let Some(long) = LONG.with_borrow_mut(|long| long.remove(&id)) else {
      return;
   };
   EXPANDED.with_borrow_mut(|expanded| expanded.insert(id));
   match comment(&long.text) {
      Ok(text) => {
         for node in &long.cut {
            long.holder.remove(node);
         }
         long.holder.insert(&text, None);
      },
      Err(err) => write(Level::Warn, &format!("a long review: {err}")),
   }
}

fn score_look(score: f64) -> Label {
   let color = if score > 0.0 {
      "text-feedback-positive"
   } else if score < 0.0 {
      "status-danger"
   } else {
      "text-muted"
   };
   look(&score.to_string(), 16, 700, color)
}

fn arrow(up: bool, vote: Option<bool>) -> Button {
   let (label, svg) = if up {
      ("Upvote", UP)
   } else {
      ("Downvote", DOWN)
   };
   Button {
      label:    label.to_owned(),
      icon:     Some(Icon::Svg(svg.to_owned())),
      style:    ButtonStyle::Icon,
      active:   vote == Some(up),
      disabled: false,
   }
}

/// Shows the new score of review `id` and the account's vote on it.
pub(super) fn voted(id: u64, score: f64, vote: Option<bool>) {
   VOTES.with_borrow(|votes| {
      if let Some(votes) = votes.get(&id) {
         let _ = votes.score.update_label(&score_look(score));
         for (node, up) in [(&votes.up, true), (&votes.down, false)] {
            let _ = node.update(&Component::Button(arrow(up, vote)));
         }
      }
   });
}

/// A review's text as Discord draws it.
fn comment(text: &str) -> Result<Node, String> {
   let Ok(body) = Node::create_markup(next_tag(), text) else {
      return text_node(text, TextStyle::Body, next_tag());
   };
   let _ = body.set_markup_look(&MarkupLook {
      centered: false,
      color:    None,
      size:     Some(15),
      weight:   None,
   });
   Ok(body)
}

pub(super) fn dismiss(tag: u32) {
   close_blocks(Some(tag));
   VIEW.with_borrow_mut(|view| {
      if view.as_ref().is_some_and(|v| v.tag == tag)
         && let Some(old) = view.take()
      {
         PROFILES.with_borrow(|profiles| {
            if let Some(known) = profiles.get(&old.user) {
               revoke(&known.tags);
            }
         });
      }
   });
}

/// Starts `user`'s reviews from the first page.
pub(super) fn reset(user: u64) {
   EXPANDED.take();
   PROFILES.with_borrow_mut(|profiles| {
      let known = profiles.entry(user).or_default();
      known.loaded = false;
      known.offset = 0;
      known.page = None;
   });
}

pub(super) fn open(user: u64) -> Result<(), String> {
   show_dialog(user)?;
   build(user)
}

fn show_dialog(user: u64) -> Result<(), String> {
   let (title, total) = PROFILES
      .with_borrow(|profiles| {
         let known = profiles.get(&user)?;
         let name = known.name.as_deref().unwrap_or("User");
         let total = count(known);
         let shown = if total == 0 {
            String::new()
         } else {
            format!(" ({total} Reviews)")
         };
         Some((format!("{name}'s Reviews{shown}"), total))
      })
      .ok_or("profile closed")?;
   let tag = next_tag();
   let root = Node::create(tag, &Component::Column(stack(Space::None, Align::Stretch)))
      .map_err(|err| err.name().to_owned())?;
   let body = text_node("Loading…", TextStyle::Muted, next_tag())?;
   root.insert(&body, None);
   // Empty, so the dialog closes from its corner rather than a Close button.
   let footer = line(Space::Sm, Align::Center)?;
   let mounted = open_dialog(
      &Dialog {
         title,
         subtitle: None,
         size: DialogSize::Medium,
      },
      &root,
      Some(&footer),
   )
   .map_err(|err| err.name().to_owned())?;
   if let Some(old) = VIEW.take() {
      PROFILES.with_borrow(|profiles| {
         if let Some(known) = profiles.get(&old.user) {
            revoke(&known.tags);
         }
      });
   }
   VIEW.set(Some(View {
      user,
      tag,
      total,
      root,
      body,
      _footer: footer,
      _mounted: mounted,
   }));
   Ok(())
}

// Older desktop hosts draw the label when the button has no native glyph.
fn icon(
   label: &str,
   glyph: Icon,
   action: Action,
   active: bool,
   disabled: bool,
) -> Result<Node, String> {
   Node::create(
      register(action),
      &Component::Button(Button {
         label: label.to_owned(),
         icon: Some(glyph),
         style: ButtonStyle::Icon,
         active,
         disabled,
      }),
   )
   .map_err(|err| err.name().to_owned())
}

/// What the account can do with a review: Report, Block and Delete.
fn actions(user: u64, review: &Review) -> Result<Vec<Node>, String> {
   let (report, block, delete) = allowed(user, review);
   let (block_label, block_icon) = if is_blocked(&review.sender) {
      ("Unblock user", UNBLOCK)
   } else {
      ("Block user", BLOCK)
   };
   [
      (
         report,
         "Report Review",
         REPORT,
         Action::Report(user, review.clone()),
      ),
      (
         block,
         block_label,
         block_icon,
         Action::Block(user, review.clone()),
      ),
      (
         delete,
         "Delete Review",
         DELETE,
         Action::Delete(user, review.clone()),
      ),
   ]
   .into_iter()
   .filter(|(on, ..)| *on)
   .map(|(_, label, svg, action)| icon(label, Icon::Svg(svg.to_owned()), action, false, false))
   .collect()
}

/// The badges after a name, by their names where a picture can't be drawn.
fn badges(sender: &Sender, header: &Node) -> Result<(), String> {
   if is_blocked(sender) {
      let blocked = icon(
         "You have blocked this user",
         Icon::Svg(BLOCK.to_owned()),
         Action::Blocks,
         false,
         false,
      )?;
      header.insert(&blocked, None);
   }
   for badge in &sender.badges {
      let picture = badge
         .icon
         .as_deref()
         .and_then(|url| image_node(url, BADGE, BADGE, next_tag()).ok());
      let shown = match picture {
         Some(picture) => picture,
         None => words(&badge.name, 12, 500, "text-muted")?,
      };
      let shown = match &badge.link {
         Some(link) if !link.is_empty() => pressable(Action::Link(link.clone()), &shown)?,
         _ => shown,
      };
      let _ = shown.set_tooltip(Some(&badge.name));
      header.insert(&shown, None);
   }
   Ok(())
}

/// `row` on the background a message has under the pointer.
fn on_hover(row: Node) -> Node {
   let holder = boxed(next_tag(), &BoxStyle {
      fill: true,
      padding: (8, 8),
      radius: 8,
      hover: Some(BoxHover {
         background: Some("message-background-hover".to_owned()),
         border:     None,
         opacity:    1.0,
      }),
      ..PLAIN
   });
   match holder {
      Ok(holder) => {
         holder.insert(&row, None);
         holder
      },
      Err(_) => row,
   }
}

fn review_row(user: u64, review: &Review, known: &Known) -> Result<Node, String> {
   let entry = line(Space::Md, Align::Start)?;
   let sender = &review.sender;
   let profile = Action::Profile(sender.discord_id.parse().unwrap_or_default());
   if let Some(avatar) = picture(sender, AVATAR) {
      entry.insert(&pressable(profile.clone(), &avatar)?, None);
   }
   let content = group(Space::Xs, Align::Stretch)?;
   let header = line(Space::Sm, Align::Center)?;
   let name = words(&sender.username, 14, 500, "channels-default")?;
   header.insert(&pressable(profile, &name)?, None);
   let system = is_system(review);
   if system {
      let badge = sunbird::plugin::ui::Badge {
         text:  "SYSTEM".to_owned(),
         color: Some(0x5865F2),
      };
      let badge = Node::create_badge(next_tag(), &badge)
         .or_else(|_| text_node("SYSTEM", TextStyle::Label, next_tag()))?;
      header.insert(&badge, None);
   }
   badges(sender, &header)?;
   if !system && !settings_flag("hideTimestamps") {
      let when = words(&date(review.timestamp), 12, 500, "text-muted")?;
      if let Some(full) = long_date(review.timestamp) {
         let _ = when.set_tooltip(Some(&full));
      }
      header.insert(&when, None);
   }
   content.insert(&header, None);
   let (text, images) = media(&review.comment);
   let cut = text
      .char_indices()
      .nth(SHORT)
      .map(|(at, _)| &text[..at])
      .filter(|_| !EXPANDED.with_borrow(|expanded| expanded.contains(&review.id)));
   if let Some(cut) = cut {
      let holder = group(Space::None, Align::Start)?;
      let short = comment(&format!("{cut}..."))?;
      let more = pressable(
         Action::Expand(review.id),
         &words("Read more", 15, 400, "text-link")?,
      )?;
      holder.insert(&short, None);
      holder.insert(&more, None);
      content.insert(&holder, None);
      LONG.with_borrow_mut(|long| {
         long.insert(review.id, Long {
            holder,
            cut: vec![short, more],
            text: text.clone(),
         })
      });
   } else if !text.is_empty() {
      content.insert(&comment(&text)?, None);
   }
   for url in images {
      if let Ok(picture) = image_node(&url, 280, 160, next_tag()) {
         content.insert(&picture, None);
      }
   }
   entry.insert(&content, None);
   if !can_vote(review) {
      return Ok(on_hover(entry));
   }
   let score = Node::create_label(next_tag(), &score_look(review.score))
      .map_err(|err| err.name().to_owned())?;
   let vote = known
      .votes
      .as_ref()
      .and_then(|votes| votes.get(&review.id).copied());
   let arrows = group(Space::None, Align::End)?;
   let point = |up: bool, color: u32| -> Result<Node, String> {
      let node = Node::create(
         register(Action::Vote(user, review.clone(), up)),
         &Component::Button(arrow(up, vote)),
      )
      .map_err(|err| err.name().to_owned())?;
      let _ = node.set_active_color(Some(color));
      arrows.insert(&node, None);
      Ok(node)
   };
   let up = point(true, POSITIVE_COLOR)?;
   let down = point(false, ERROR_COLOR)?;
   let votes = line(Space::Xs, Align::Center)?;
   votes.insert(&score, None);
   votes.insert(&arrows, None);
   entry.insert(&votes, None);
   VOTES.with_borrow_mut(|votes| votes.insert(review.id, Votes { score, up, down }));
   let tools = actions(user, review)?;
   if let Ok(hover) = Node::create_hover_row(next_tag()) {
      hover.insert(&entry, None);
      for tool in &tools {
         hover.insert(tool, None);
      }
      Ok(on_hover(hover))
   } else {
      let bar = line(Space::Xs, Align::Center)?;
      for tool in &tools {
         bar.insert(tool, None);
      }
      content.insert(&bar, None);
      Ok(on_hover(entry))
   }
}

/// Page numbers as pills, the current one filled, between chevrons.
fn pager(user: u64, known: &Known) -> Result<Option<Node>, String> {
   let current = known.offset / PAGE_SIZE + 1;
   let more = known.page.as_ref().and_then(|p| p.has_next_page);
   let last = count(known)
      .div_ceil(PAGE_SIZE)
      .max(current + u32::from(more == Some(true)));
   if last <= 1 {
      return Ok(None);
   }
   let bar = line(Space::Xs, Align::Center)?;
   let target = |page: u32| Action::Page(user, page.saturating_sub(1).saturating_mul(PAGE_SIZE));
   let arrow = |label: &str, glyph: &str, page: u32, enabled: bool| {
      icon(
         label,
         Icon::Mana(glyph.to_owned()),
         target(page),
         false,
         !enabled,
      )
   };
   bar.insert(
      &arrow(
         "Previous page",
         "ChevronSmallLeft",
         current - 1,
         current > 1,
      )?,
      None,
   );
   let mut prev = 0;
   let start = current
      .saturating_sub(1)
      .max(1)
      .min(last.saturating_sub(2).max(1));
   for page in [1, start, start + 1, start + 2, last] {
      if page <= prev || page > last {
         continue;
      }
      if page > prev + 1 {
         bar.insert(&text_node("…", TextStyle::Muted, next_tag())?, None);
      }
      let number = button_node(
         &page.to_string(),
         ButtonStyle::Pill,
         current == page,
         register(target(page)),
      )?;
      bar.insert(&number, None);
      prev = page;
   }
   let next = more.unwrap_or(current < last);
   bar.insert(
      &arrow("Next page", "ChevronSmallRight", current + 1, next)?,
      None,
   );
   let center = group(Space::None, Align::Center)?;
   center.insert(&bar, None);
   Ok(Some(center))
}

/// The review field with its Send beside it, which Enter presses.
fn composer(user: u64, known: &Known, body: &Node) -> Result<(), String> {
   if token().is_empty() {
      body.insert(&login_node(user)?, None);
      return Ok(());
   }
   let reviewed = known
      .page
      .iter()
      .flat_map(|page| &page.reviews)
      .any(is_mine);
   let placeholder = match known.name.as_ref() {
      Some(name) if reviewed => format!("Update review for @{name}"),
      Some(name) => format!("Review @{name}"),
      None => "Write a review".to_owned(),
   };
   let tag = register(Action::Send(user));
   let input = Node::create(
      tag,
      &Component::Input(Input {
         initial: DRAFTS
            .with_borrow(|drafts| drafts.get(&user).cloned())
            .unwrap_or_default(),
         placeholder,
         style: InputStyle::Plain,
         multiline: false,
      }),
   )
   .map_err(|err| err.name().to_owned())?;
   let bar = line(Space::Sm, Align::Center)?;
   bar.insert(&input, None);
   bar.insert(
      &button_node("Send", ButtonStyle::Primary, false, tag)?,
      None,
   );
   body.insert(&bar, None);
   Ok(())
}

pub(super) fn draw(user: u64) -> Result<(), String> {
   // Dialog titles are fixed when opened. Replace it only if a write changed
   // the total.
   let shown = VIEW.with_borrow(|view| Some(view.as_ref().filter(|v| v.user == user)?.total));
   if let Some(shown) = shown
      && PROFILES.with_borrow(|profiles| {
         profiles
            .get(&user)
            .is_some_and(|known| known.page.is_some() && count(known) != shown)
      })
   {
      show_dialog(user)?;
   }
   VIEW.with_borrow_mut(|view| {
      let Some(view) = view.as_mut().filter(|view| view.user == user) else {
         return Ok(());
      };
      PROFILES.with_borrow(|profiles| -> Result<(), String> {
         let Some(known) = profiles.get(&user) else {
            return Ok(());
         };
         VOTES.take();
         LONG.take();
         let body = group(Space::Md, Align::Stretch)?;
         if let Some(err) = &known.load_error {
            body.insert(
               &text_color(
                  &format!("Couldn't load reviews: {err}"),
                  TextStyle::Muted,
                  ERROR_COLOR,
                  next_tag(),
               )?,
               None,
            );
         }

         let reviews = known
            .page
            .as_ref()
            .map_or(&[][..], |page| page.reviews.as_slice());
         let list = make(&Component::Scroll(Scroll {
            max_height: Some(560),
            columns:    1,
         }))?;
         if known.page.is_some() && reviews.is_empty() {
            let what = if known.server { "server" } else { "user" };
            let nobody = format!(
               "Looks like nobody reviewed this {what} yet. You could be the first!"
            );
            list.insert(&text_node(&nobody, TextStyle::Muted, next_tag())?, None);
         }
         // The account's own shows by the field that changes it.
         for review in reviews.iter().filter(|review| !is_mine(review)) {
            list.insert(&review_row(user, review, known)?, None);
         }
         body.insert(&list, None);
         if let Some(own) = reviews.iter().find(|review| is_mine(review)) {
            body.insert(&review_row(user, own, known)?, None);
         }
         composer(user, known, &body)?;
         if let Some(bar) = pager(user, known)? {
            body.insert(&bar, None);
         }
         view.root.remove(&view.body);
         view.root.insert(&body, None);
         view.body = body;
         Ok(())
      })
   })
}
