use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::{
   commands_handler::Outcome,
   ui_handler::Event,
};
use sunbird::plugin::{
   commands::{
      Command,
      declare,
   },
   discord::get,
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   json::Value,
   log::{
      Level,
      write as log_write,
   },
   settings::{
      self,
      Kind,
      Spec,
   },
   tweaks::{
      Held as TweakHold,
      take,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Input,
      InputStyle,
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      Text,
      TextStyle,
      choose,
      copy,
      open_page,
      toast,
   },
};

const OPEN_KEY: &str = "open";
const COMMAND_TAG: u32 = 1;
/// Discord's relationship type for a block.
const BLOCKED: i64 = 2;
const ROW_ACTIONS: u32 = 2;

#[derive(Clone)]
struct Blocked {
   id:       u64,
   username: String,
   global:   Option<String>,
}

impl Blocked {
   fn shown_name(&self) -> &str {
      self.global.as_deref().unwrap_or(&self.username)
   }

   /// Equicord's filter: the exact id, or a part of the username or display
   /// name.
   fn matches(&self, search: &str) -> bool {
      search.is_empty()
         || self.id.to_string() == search
         || self.username.to_lowercase().contains(search)
         || self
            .global
            .as_deref()
            .is_some_and(|global| global.to_lowercase().contains(search))
   }
}

struct Page {
   _mounted:  Mounted,
   tag:       u32,
   scroll:    Node,
   list:      Node,
   search:    String,
   first_row: u32,
   shown:     Vec<Blocked>,
}

#[derive(Default)]
struct Held {
   users:    Vec<Blocked>,
   page:     Option<Page>,
   _command: Option<Command>,
}

thread_local! {
   static HELD: RefCell<Held> = RefCell::new(Held::default());
   static NEXT_TAG: Cell<u32> = const { Cell::new(16) };
   static LOADING: Cell<bool> = const { Cell::new(false) };
   static SKIP_PROMPT: RefCell<Option<TweakHold>> = const { RefCell::new(None) };
}

/// Fresh tags for each page build, so a press on a list that was replaced finds
/// nothing.
fn tags(count: u32) -> Option<u32> {
   NEXT_TAG.with(|next| {
      let base = next.get();
      next.set(base.checked_add(count)?);
      Some(base)
   })
}

fn node(tag: u32, component: &Component) -> Option<Node> {
   Node::create(tag, component).ok()
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn label(value: &str, style: TextStyle) -> Option<Node> {
   node(
      0,
      &Component::Text(Text {
         value: value.to_owned(),
         style,
         color: None,
      }),
   )
}

fn button(tag: u32, title: &str, icon: Option<&str>, style: ButtonStyle) -> Option<Node> {
   node(
      tag,
      &Component::Button(Button {
         label: title.to_owned(),
         icon: icon.map(|icon| Icon::Mana(icon.to_owned())),
         style,
         active: false,
         disabled: false,
      }),
   )
}

fn parse_blocked(body: &str) -> Option<Vec<Blocked>> {
   let list = Value::parse(body)?;
   let mut users: Vec<Blocked> = list
      .items()
      .into_iter()
      .filter(|entry| entry.get("type").and_then(|kind| kind.integer()) == Some(BLOCKED))
      .filter_map(|entry| {
         let user = entry.get("user");
         let id = entry
            .get("id")
            .and_then(|id| id.unsigned())
            .or_else(|| user.as_ref()?.get("id")?.unsigned())?;
         let field = |key: &str| {
            user
               .as_ref()?
               .get(key)?
               .text()
               .filter(|text| !text.is_empty())
         };
         Some(Blocked {
            id,
            username: field("username").unwrap_or_else(|| id.to_string()),
            global: field("global_name"),
         })
      })
      .collect();
   users.sort_by_cached_key(|user| user.shown_name().to_lowercase());
   Some(users)
}

async fn fetch_blocked() -> Result<Vec<Blocked>, String> {
   let response = get("/users/@me/relationships".to_owned())
      .await
      .map_err(|err| format!("{err:?}"))?;
   if !(200..300).contains(&response.status) {
      return Err(format!("HTTP {}", response.status));
   }
   parse_blocked(&response.body).ok_or_else(|| "unreadable reply".to_owned())
}

fn rows(users: &[Blocked], search: &str) -> Option<(Node, u32, Vec<Blocked>)> {
   let list = node(0, &Component::Column(stack(Space::Sm, Align::Stretch)))?;
   let search = search.trim().to_lowercase();
   let shown: Vec<Blocked> = users
      .iter()
      .filter(|user| user.matches(&search))
      .cloned()
      .collect();
   if shown.is_empty() {
      let empty = if users.is_empty() {
         "You have not blocked anyone"
      } else {
         "Nobody matches that search"
      };
      list.insert(&label(empty, TextStyle::Muted)?, None);
   }
   let count = u32::try_from(shown.len()).ok()?;
   let first = tags(count.checked_mul(ROW_ACTIONS)?.max(1))?;
   for (index, user) in (0u32..).zip(&shown) {
      let row = node(0, &Component::Row(stack(Space::Md, Align::Center)))?;
      let names = node(0, &Component::Column(stack(Space::None, Align::Start)))?;
      names.insert(&label(user.shown_name(), TextStyle::Body)?, None);
      let handle = if user.global.is_some() {
         format!("@{}  {}", user.username, user.id)
      } else {
         user.id.to_string()
      };
      names.insert(&label(&handle, TextStyle::Muted)?, None);
      row.insert(&names, None);
      let base = first + ROW_ACTIONS * index;
      row.insert(
         &button(base, "Copy ID", Some("Id"), ButtonStyle::Secondary)?,
         None,
      );
      row.insert(
         &button(base + 1, "Unblock", None, ButtonStyle::Danger)?,
         None,
      );
      list.insert(&row, None);
   }
   Some((list, first, shown))
}

fn open(users: Vec<Blocked>) -> Option<()> {
   let tag = tags(2)?;
   let root = node(tag, &Component::Column(stack(Space::Md, Align::Stretch)))?;
   root.insert(
      &label(&format!("{} blocked", users.len()), TextStyle::Label)?,
      None,
   );
   root.insert(
      &node(
         tag + 1,
         &Component::Input(Input {
            initial:     String::new(),
            placeholder: "Search blocked users".to_owned(),
            style:       InputStyle::Search,
            multiline:   false,
         }),
      )?,
      None,
   );
   let scroll = node(
      0,
      &Component::Scroll(Scroll {
         max_height: None,
         columns:    1,
      }),
   )?;
   let (list, first_row, shown) = rows(&users, "")?;
   scroll.insert(&list, None);
   root.insert(&scroll, None);
   // The old page goes down with its `Mounted` when this one replaces it.
   let mounted = open_page("Blocked Users", &root).ok()?;
   HELD.with_borrow_mut(|held| {
      held.users = users;
      held.page = Some(Page {
         _mounted: mounted,
         tag,
         scroll,
         list,
         search: String::new(),
         first_row,
         shown,
      });
   });
   Some(())
}

fn redraw() {
   HELD.with_borrow_mut(|held| {
      let Held { users, page, .. } = held;
      let Some(page) = page.as_mut() else {
         return;
      };
      let Some((list, first_row, shown)) = rows(users, &page.search) else {
         return;
      };
      page.scroll.remove(&page.list);
      page.scroll.insert(&list, None);
      page.list = list;
      page.first_row = first_row;
      page.shown = shown;
   });
}

async fn load_and_open() {
   if LOADING.replace(true) {
      return;
   }
   let result = fetch_blocked().await;
   LOADING.set(false);
   match result {
      Ok(users) => {
         if open(users).is_none() {
            toast("Could not open the blocked users page");
         }
      },
      Err(reason) => toast(&format!("Could not load blocked users ({reason})")),
   }
}

async fn unblock(user: Blocked) {
   let name = user.shown_name().to_owned();
   let confirm = choose(
      Some(format!("Unblock {name}?")),
      Some("They will be able to message you and see your profile again".to_owned()),
      vec![
         Choice {
            label:  "Unblock".to_owned(),
            icon:   None,
            danger: true,
         },
         Choice {
            label:  "Cancel".to_owned(),
            icon:   None,
            danger: false,
         },
      ],
   )
   .await;
   if confirm != Some(0) {
      return;
   }
   let result = send(Write {
      method: WriteMethod::Delete,
      path:   format!("/users/@me/relationships/{}", user.id),
      body:   None,
   })
   .await;
   match result {
      Ok(response) if (200..300).contains(&response.status) => {
         HELD.with_borrow_mut(|held| held.users.retain(|other| other.id != user.id));
         redraw();
         toast(&format!("Unblocked {name}"));
      },
      Ok(response) => {
         toast(&format!(
            "Could not unblock {name} (HTTP {})",
            response.status
         ))
      },
      Err(err) => toast(&format!("Could not unblock {name} ({err:?})")),
   }
}

/// The user and action a row button stands for.
fn row_target(tag: u32) -> Option<(Blocked, u32)> {
   HELD.with_borrow(|held| {
      let page = held.page.as_ref()?;
      let offset = tag.checked_sub(page.first_row)?;
      let user = page
         .shown
         .get(usize::try_from(offset / ROW_ACTIONS).ok()?)?;
      Some((user.clone(), offset % ROW_ACTIONS))
   })
}

struct BetterBlockedUsers;

#[sunbird_sdk::plugin(
   grants: [discord_write],
   description: "A searchable list of the users you blocked, and their profiles open without the \"view anyway?\" prompt",
   version: "1.0.0",
   author: "Cindercord",
)]
impl Plugin for BetterBlockedUsers {
   async fn init() -> Result<(), String> {
      settings::define(&[Spec {
         key:         OPEN_KEY.to_owned(),
         title:       "Blocked users".to_owned(),
         description: Some(
            "Search and unblock the users you blocked. /blocked opens it too".to_owned(),
         ),
         kind:        Kind::Button(Some(Icon::Mana("MagnifyingGlass".to_owned()))),
      }]);
      let command = declare(
         COMMAND_TAG,
         "blocked",
         "Lists the users you blocked, with search",
         None,
         &[],
      )
      .inspect_err(|err| log_write(Level::Warn, &format!("/blocked is unavailable ({err:?})")))
      .ok();
      HELD.with_borrow_mut(|held| held._command = command);
      match take(sunbird_sdk::Tweak::SkipBlockedProfilePrompt.name()) {
         Ok(tweak) => SKIP_PROMPT.set(Some(tweak)),
         Err(err) => {
            log_write(
               Level::Warn,
               &format!(
                  "Blocked profiles still ask before opening here: {}",
                  err.name()
               ),
            );
         },
      }
      Ok(())
   }

   async fn setting_pressed(key: String) {
      if key == OPEN_KEY {
         load_and_open().await;
      }
   }

   async fn command(_tag: u32, _args: String, _place: Place) -> Outcome {
      load_and_open().await;
      Outcome::None
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      let Some(page_tag) = HELD.with_borrow(|held| held.page.as_ref().map(|page| page.tag)) else {
         return;
      };
      match event {
         Event::Dismissed if tag == page_tag => HELD.with_borrow_mut(|held| held.page = None),
         Event::Input(text) | Event::Submit(text) if tag == page_tag + 1 => {
            HELD.with_borrow_mut(|held| {
               if let Some(page) = held.page.as_mut() {
                  page.search = text;
               }
            });
            redraw();
         },
         Event::Press => {
            let Some((user, action)) = row_target(tag) else {
               return;
            };
            if action == 0 {
               copy(&user.id.to_string());
               toast("Copied the user ID");
            } else {
               unblock(user).await;
            }
         },
         _ => {},
      }
   }
}
