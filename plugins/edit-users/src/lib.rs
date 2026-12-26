//! Customizes how other people appear, by changing them on their way into
//! Discord. A picture from the web or a file goes the same way, under a name the
//! client gives it in place of Discord's hash.

mod dialog;
mod edits;
mod pictures;
mod shop;

use std::cell::RefCell;

use dialog::{
   Editor,
   Person,
   Tab,
   Then,
};
use edits::{
   Edit,
   Edits,
   clean,
};
use exports::sunbird::plugin::{
   rewrite_handler::Verdict,
   ui_handler::Event,
};
use sunbird::plugin::{
   commands::{
      Argument,
      Command,
      Outcome,
      Parameter,
      ParameterKind,
      Value as Given,
      declare,
   },
   discord::{
      Interceptor,
      Request,
      Response,
      Route,
   },
   discord_write::intercept_responses,
   entities::Body,
   files::open as open_file,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   rewrite::{
      enqueue_update,
      intercept,
   },
   stores::{
      Cell,
      find_message,
      sql,
   },
   settings::{
      Kind,
      Spec,
      define,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Action,
      Choice,
      Decorator,
      MenuAction,
      MenuTarget,
      Piece,
      Rendered,
      add_menu_action,
      current_place,
      decorate,
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   Decoration,
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Detail,
   Event as Gateway,
   PresenceOp,
   ProfileKind,
   Surface,
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Message,
   Other,
   Response,
   Connected,
   Refresh,
   Menu,
   Dialog,
   Tabs,
   Name,
   NameColor,
   ClearNameColor,
   OverrideRoles,
   HideNicks,
   PreferNicks,
   DefaultAvatar,
   HideAvatars,
   KeepAvatars,
   KeepBanners,
   ChooseImage,
   ImageUrl,
   ResetImage,
   ProfileMenu,
   BannerColor,
   ClearBannerColor,
   HideBanners,
   Pronouns,
   ClearDecoration,
   ClearEffect,
   ClearNameplate,
   ClearFrame,
   ShopLink,
   ApplyItem,
   OpenShop,
   CopyFrom,
   CopyCosmetics,
   PickTag,
   ResetAll,
   Save,
   MessageTag,
   MemberColor,
   EditCommand,
   ResetCommand,
}

/// Discord's own limit on display names.
const NAME_MAX: usize = 32;
/// How many servers a person is asked for again in.
const ASKED_GUILDS: usize = 10;
/// Where people's user objects reach the client, as no-profile-themes found.
const EVENTS: [(Hook, &str); 15] = [
   (Hook::Message, Gateway::MessageCreate.name()),
   (Hook::Message, Gateway::MessageUpdate.name()),
   (Hook::Other, Gateway::Ready.name()),
   (Hook::Other, "INITIAL_GUILD"),
   (Hook::Other, Gateway::GuildCreate.name()),
   (Hook::Other, "GUILD_MEMBER_ADD"),
   (Hook::Other, Gateway::GuildMemberUpdate.name()),
   (Hook::Other, "GUILD_MEMBERS_CHUNK"),
   (Hook::Other, "GUILD_MEMBER_LIST_UPDATE"),
   (Hook::Other, "PRESENCE_UPDATE"),
   (Hook::Other, "THREAD_MEMBERS_UPDATE"),
   (Hook::Other, Gateway::ChannelCreate.name()),
   (Hook::Other, Gateway::RelationshipAdd.name()),
   (Hook::Other, Gateway::RelationshipUpdate.name()),
   (Hook::Connected, Gateway::ReadySupplemental.name()),
];

const RESPONSES: [Api; 6] = [
   Api::Messages,
   Api::Message,
   Api::Search,
   Api::Pins,
   Api::Profile,
   Api::Relationships,
];

#[derive(Default)]
struct State {
   edits:        Edits,
   hooks:        Vec<Subscription>,
   interceptors: Vec<Interceptor>,
   _action:      Option<Action>,
   _commands:    Vec<Command>,
   /// The row in the profile's three-dot menu.
   _profile:     Vec<Listener>,
   /// Draws the message tags and username colors, while anyone has one.
   tagged:       Option<Decorator>,
   /// Draws the username colors in the member list.
   colored:      Option<Decorator>,
   editing:      Option<Editor>,
   opened:       u64,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
   /// Pictures of an import still being saved, which a later edit of it may
   /// wear.
   static IMPORTED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
   /// Whether the client colors names over their roles, which the dialog asks
   /// while the state is lent out.
   static COLORS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
   /// Whether it can take Discord's own tag off a name.
   static HIDES_TAGS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl State {
   /// Hooks payloads only while someone is edited, so the plugin costs nothing
   /// otherwise.
   fn arm(&mut self) {
      self.arm_tags();
      if self.edits.0.is_empty() {
         self.hooks.clear();
         self.interceptors.clear();
         return;
      }
      if !self.hooks.is_empty() {
         return;
      }
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      for (hook, event) in EVENTS {
         let hooked = if hook == Hook::Connected {
            subscribe(hook.into(), event, all)
         } else {
            intercept(hook.into(), event, all)
         };
         match hooked {
            Ok(subscription) => self.hooks.push(subscription),
            Err(err) => write(Level::Warn, &format!("{event} keeps real names: {err:?}")),
         }
      }
      self.interceptors = RESPONSES
         .into_iter()
         .map(|api| {
            intercept_responses(Hook::Response.into(), &Route {
               method:   None,
               endpoint: api.into(),
            })
         })
         .collect();
   }

   fn arm_tags(&mut self) {
      let colors = COLORS.get() && self.edits.0.values().any(|edit| own_color(edit).is_some());
      if !colors {
         self.colored = None;
      } else if let Some(colored) = &self.colored {
         colored.invalidate(None);
      } else {
         self.colored = decorate(Hook::MemberColor.into(), Decoration::MemberName.name(), 0)
            .inspect_err(|err| {
               write(
                  Level::Warn,
                  &format!("role colors stay in the member list: {}", err.name()),
               );
            })
            .ok();
      }
      if !colors && self.edits.0.values().all(|edit| edit.tag.is_empty()) {
         self.tagged = None;
         return;
      }
      if let Some(tagged) = &self.tagged {
         tagged.invalidate(None);
         return;
      }
      match decorate(Hook::MessageTag.into(), Decoration::AuthorName.name(), 0) {
         Ok(tagged) => {
            let _ = tagged.set_tag(true);
            self.tagged = Some(tagged);
         },
         Err(err) => write(Level::Warn, &format!("no message tags: {}", err.name())),
      }
   }
}

/// The user as the client's cache holds them.
async fn cached(user: u64) -> Option<Value> {
   let rows = sql(
      "SELECT CAST(v AS TEXT) FROM users WHERE k = ? LIMIT 1".to_owned(),
      vec![format!("{user:020}")],
   )
   .await
   .ok()?;
   match rows.rows.first()?.first()? {
      Cell::Text(text) => Value::parse(text),
      Cell::Blob(bytes) => Value::parse(std::str::from_utf8(bytes).ok()?),
      _ => None,
   }
}

fn said(user: &Value, key: &str) -> Option<String> {
   user.get(key)?.text().filter(|text| !text.is_empty())
}

/// Hands the client one of `user`'s newest cached messages again with its
/// author as they were, and with `edit` on them while `edited`, which its
/// stores take the person from, so it redraws them now instead of on their next
/// event. The host refuses a message holding a link off Discord, so the next
/// newest is tried.
async fn refresh(user: u64, edit: &Edit, edited: bool) {
   let rows = sql(
      "SELECT substr(k, -20) FROM messages WHERE json_extract(CAST(v AS TEXT), '$.author.id') = ? \
       ORDER BY substr(k, -20) DESC LIMIT 8"
         .to_owned(),
      vec![user.to_string()],
   )
   .await;
   let rows = match rows {
      Ok(rows) => rows,
      Err(err) => {
         write(Level::Warn, &format!("finding a message to redraw: {err}"));
         return;
      },
   };
   for row in rows.rows {
      let Some(Cell::Text(id)) = row.into_iter().next() else {
         continue;
      };
      let Ok(id) = id.parse() else {
         continue;
      };
      let Some(copy) = find_message(id)
         .await
         .and_then(|message| message.detach().ok())
      else {
         continue;
      };
      let json = copy.json();
      let Some(author) = json.get("author") else {
         continue;
      };
      edit.restore_user(&author);
      if edited {
         edit.apply_user(&author);
         if let Some(member) = json.get("member") {
            edit.apply_member(&member);
         }
      }
      if enqueue_update(&copy).is_ok() {
         return;
      }
   }
}

async fn refresh_all() {
   let edited = STATE.with_borrow(|state| {
      state
         .edits
         .0
         .iter()
         .map(|(id, edit)| (*id, edit.clone()))
         .collect::<Vec<_>>()
   });
   for (user, edit) in edited {
      refresh(user, &edit, true).await;
   }
}

/// Shows `user` as `edit` has them from now on, or as themselves again when it
/// is blank.
async fn save(user: u64, mut edit: Edit) {
   let before = STATE
      .with_borrow(|state| state.edits.0.get(&user).map(Edit::names))
      .unwrap_or_default();
   let known = STATE.with_borrow(|state| {
      let edit = state.edits.0.get(&user)?;
      Some((edit.original.clone(), edit.real.clone()))
   });
   match known {
      Some((original, real)) => {
         edit.original = original;
         edit.real = real;
      },
      None if edit.is_blank() => return,
      None => {
         if let Some(cached) = cached(user).await {
            edit.learn(edits::Seen::of(user, &cached));
         }
      },
   }
   let kept = !edit.is_blank();
   STATE.with_borrow_mut(|state| {
      if kept {
         state.edits.0.insert(user, edit.clone());
      } else {
         state.edits.0.remove(&user);
      }
      state.edits.save();
      state.arm();
   });
   refresh(user, &edit, kept).await;
   ask_again(user).await;
   forget_unused(before.into_iter().flatten());
}

/// Has the client drop those of the pictures `names` that no edit wears.
fn forget_unused(names: impl Iterator<Item = String>) {
   let dropped = names.filter(|name| {
      !IMPORTED.with_borrow(|imported| imported.contains(name))
         && STATE.with_borrow(|state| {
         !state
            .edits
            .0
            .values()
            .any(|edit| edit.names().into_iter().flatten().any(|held| held == *name))
      })
   });
   for name in dropped {
      pictures::forget(&name);
   }
}

/// Has Discord send `user` as a member again, of the open server and others
/// they are cached in, which comes through [`EditUsers::rewrite`] and redraws
/// their names, pictures and roles at once.
async fn ask_again(user: u64) {
   let rows = sql(
      "SELECT substr(k, 1, 20) FROM members WHERE k LIKE ? LIMIT 200".to_owned(),
      vec![format!("%:{user:020}")],
   )
   .await;
   let open = current_place().guild;
   let mut guilds = rows
      .map(|rows| rows.rows)
      .unwrap_or_default()
      .into_iter()
      .filter_map(|row| {
         match row.first()? {
            Cell::Text(text) => text.parse::<u64>().ok(),
            _ => None,
         }
      })
      .collect::<Vec<_>>();
   guilds.sort_by_key(|guild| Some(*guild) != open);
   guilds.truncate(ASKED_GUILDS);
   if guilds.is_empty() {
      return;
   }
   let guilds = guilds
      .iter()
      .map(|guild| format!("\"{guild}\""))
      .collect::<Vec<_>>()
      .join(",");
   // Older hosts take no requests, and the person redraws on their next event.
   let _ = call(
      Surface::Presence.name(),
      PresenceOp::RequestMembers.name(),
      &format!("{{\"guilds\":[{guilds}],\"user_ids\":[\"{user}\"]}}"),
   );
}

/// Gives `user` only a new name, or their own again with a blank one. The name
/// they had is returned.
async fn rename(user: u64, name: String) -> Option<String> {
   let mut edit = STATE
      .with_borrow(|state| state.edits.0.get(&user).cloned())
      .unwrap_or_default();
   let old = std::mem::replace(&mut edit.name, name);
   save(user, edit).await;
   (!old.is_empty()).then_some(old)
}

/// The color that goes over the roles' of someone edited, as Discord takes it.
fn own_color(edit: &Edit) -> Option<String> {
   (edit.has(edits::OVERRIDE_ROLE_COLOR) && !edit.color.is_empty())
      .then(|| format!("#{}", edit.color))
}

/// Whether the client can take Discord's own tag off a name.
pub fn hides_tags() -> bool {
   HIDES_TAGS.get()
}

/// Whether the client can put a color over the roles'.
pub fn colors_names() -> bool {
   COLORS.get()
}

/// The words of the original's tags, as Discord writes them after a name.
fn tag_text(tag: &str) -> Option<&'static str> {
   match tag {
      "BOT" => Some("APP"),
      "OFFICIAL" => Some("OFFICIAL"),
      "SERVER" => Some("SERVER"),
      "ORIGINAL_POSTER" => Some("OP"),
      _ => None,
   }
}

async fn open_editor(user: u64) {
   let serial = STATE.with_borrow_mut(|state| {
      state.opened += 1;
      state.opened
   });
   let edit = STATE.with_borrow(|state| state.edits.0.get(&user).cloned());
   let cached = cached(user).await;
   let username = cached.as_ref().and_then(|user| said(user, "username"));
   let own = match &edit {
      // The cache holds the edited one.
      Some(edit) => edit.original.clone(),
      None => cached.as_ref().and_then(|user| said(user, "global_name")),
   };
   let avatar = edit
      .as_ref()
      .and_then(|edit| edit.real.get("avatar"))
      .map(|json| Value::parse(json).and_then(|avatar| avatar.text()))
      .unwrap_or_else(|| cached.as_ref().and_then(|user| said(user, "avatar")));
   let banner = edit
      .as_ref()
      .and_then(|edit| edit.real.get("banner"))
      .map(|json| Value::parse(json).and_then(|banner| banner.text()))
      .unwrap_or_else(|| cached.as_ref().and_then(|user| said(user, "banner")));
   let person = Person {
      id: user,
      shown: own.or_else(|| username.clone()).unwrap_or_default(),
      username: username.unwrap_or_default(),
      avatar,
      banner,
   };
   // Someone else's was asked for while the cache was read.
   if STATE.with_borrow(|state| state.opened != serial) {
      return;
   }
   match Editor::open(serial, person, edit.unwrap_or_default()) {
      Ok(editor) => {
         let old = STATE.with_borrow_mut(|state| state.editing.replace(editor));
         drop(old);
      },
      Err(err) => {
         write(
            Level::Warn,
            &format!("the edit dialog did not open: {}", err.name()),
         )
      },
   }
}

/// Gives the dialog `serial`, if it is still open, what a lookup brought.
fn deliver(serial: u64, found: Result<shop::Worn, String>, copied: bool) {
   STATE.with_borrow_mut(|state| {
      if let Some(editor) = &mut state.editing
         && editor.serial == serial
      {
         editor.finish(found, copied);
         let _ = editor.draw();
      }
   });
}

/// Has the dialog `serial` take a picture the user picks for `tab`.
async fn pick(serial: u64, tab: Tab) {
   let types = pictures::TYPES.map(str::to_owned).to_vec();
   let picked = open_file("Choose Image".to_owned(), types).await;
   STATE.with_borrow_mut(|state| {
      let Some(editor) = state
         .editing
         .as_mut()
         .filter(|editor| editor.serial == serial)
      else {
         return;
      };
      match picked {
         Ok(Some(picked)) => editor.choose(tab, picked.bytes),
         Ok(None) => return,
         Err(err) => editor.fail(tab, err),
      }
      let _ = editor.draw();
   });
}

/// `edit` with the client's names for its pictures. The dialog `serial` stays
/// open and says why when one can't be used.
fn with_pictures(serial: u64, mut edit: Edit) -> Result<Edit, ()> {
   if name_pictures(serial, &mut edit).is_err() {
      forget_unused(edit.names().into_iter().flatten());
      return Err(());
   }
   Ok(edit)
}

fn name_pictures(serial: u64, edit: &mut Edit) -> Result<(), ()> {
   STATE.with_borrow_mut(|state| {
      let Some(editor) = state
         .editing
         .as_mut()
         .filter(|editor| editor.serial == serial)
      else {
         return Err(());
      };
      let mut chosen = editor.chosen.clone().into_iter();
      for (tab, picture) in [
         (Tab::Avatar, &mut edit.avatar),
         (Tab::Banner, &mut edit.banner),
      ] {
         picture.link = None;
         if !picture.url.is_empty() {
            let link = pictures::is_web(&picture.url)
               .then(|| pictures::keep_url(&picture.url))
               .flatten();
            if link.is_none() && pictures::drawn() {
               editor.refuse(tab);
               let _ = editor.draw();
               return Err(());
            }
            picture.link = link;
         }
         if let Some((bytes, _)) = chosen.next().flatten() {
            match pictures::keep_file(&bytes) {
               Ok(name) => picture.file = Some(name),
               Err(message) => {
                  editor.fail(tab, message);
                  let _ = editor.draw();
                  return Err(());
               },
            }
         }
      }
      Ok(())
   })
}

fn found(
   worn: Result<Option<shop::Worn>, String>,
   none: &str,
   failed: &str,
) -> Result<shop::Worn, String> {
   match worn {
      Ok(Some(worn)) if worn.iter().any(Option::is_some) => Ok(worn),
      Ok(Some(_)) => Err(none.to_owned()),
      Ok(None) => Err(failed.to_owned()),
      Err(err) => {
         write(Level::Error, &format!("{failed} {err}"));
         Err(failed.to_owned())
      },
   }
}

fn user_of(arguments: &[Argument]) -> Option<u64> {
   arguments.iter().find_map(|argument| {
      match argument.value {
         Given::User(id) => Some(id),
         _ => None,
      }
   })
}

fn parameter(name: &str, description: &str, kind: ParameterKind) -> Parameter {
   Parameter {
      name: name.to_owned(),
      description: description.to_owned(),
      kind,
      required: true,
   }
}

fn button(key: &str, title: &str, description: Option<&str>) -> Spec {
   Spec {
      key:         key.to_owned(),
      title:       title.to_owned(),
      description: description.map(str::to_owned),
      kind:        Kind::Button(None),
   }
}

const IMPORT: &str = "importImages";
const EXPORT: &str = "exportImages";
const EDIT_ROW: &str = "vc-edit-user";

struct EditUsers;

#[sunbird_sdk::plugin(
   grants: [rewrite, discord_write, http, files, surfaces],
   description: "Customize how users appear in your Discord client.",
   version: "0.3.0",
   min_sunbird: "2026.12.24.0100",
   author: "Bilgi, based on Vencord's EditUsers by V",
   tags: Hook,
)]
impl Plugin for EditUsers {
   async fn init() -> Result<(), String> {
      let row = MenuAction {
         row:         Choice {
            label:  "Edit User".to_owned(),
            icon:   Some(Icon::Mana("Pencil".to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      };
      let action = add_menu_action(Hook::Menu.into(), MenuTarget::User, &row)
         .inspect_err(|err| {
            write(
               Level::Info,
               &format!("no menu row on people: {}", err.name()),
            )
         })
         .ok();
      let user = || parameter("user", "Who to rename", ParameterKind::User);
      let commands = [
         declare(
            Hook::EditCommand.into(),
            "editname",
            "Sets the name you see for someone, on this device only",
            None,
            &[
               user(),
               parameter("name", "The name to show", ParameterKind::Text),
            ],
         ),
         declare(
            Hook::ResetCommand.into(),
            "resetname",
            "Shows someone under their own name again",
            None,
            &[user()],
         ),
      ];
      let commands = commands
         .into_iter()
         .filter_map(|command| {
            command
               .inspect_err(|err| write(Level::Warn, &format!("no name command: {err:?}")))
               .ok()
         })
         .collect();
      let parts = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      )
      .map(DecorationParts::new)
      .unwrap_or_default();
      COLORS.set(parts.has(DecorationPart::NameColor));
      HIDES_TAGS.set(parts.has(DecorationPart::HideTag));
      pictures::probe();
      if pictures::drawn() {
         define(&[
            button(
               IMPORT,
               "Import Images",
               Some(
                  "Back up local avatars and banners. Import replaces matching images by user ID.",
               ),
            ),
            button(EXPORT, "Export Images", None),
         ]);
      }
      let profile = [ProfileKind::OverflowRows, ProfileKind::Pressed]
         .into_iter()
         .map(|kind| {
            listen(
               Hook::ProfileMenu.into(),
               Surface::Profile.name(),
               kind.name(),
               "null",
            )
         })
         .collect::<Result<Vec<_>, _>>()
         .unwrap_or_default();
      STATE.with_borrow_mut(|state| {
         state.edits = Edits::load();
         state._action = action;
         state._commands = commands;
         state._profile = profile;
         state.arm();
      });
      defer(Hook::Refresh.into(), 0);
      Ok(())
   }

   fn rewrite(tag: Hook, payload: &Payload) -> Verdict {
      STATE.with_borrow_mut(|state| {
         if tag != Hook::Message || state.edits.involves(payload) {
            state.edits.rewrite(&payload.json(), current_user());
         }
      });
      Verdict::Keep
   }

   async fn gateway_event(_tag: Hook, _payload: &Payload) {
      // A READY too large for the host to rewrite hands the client real names.
      refresh_all().await;
   }

   async fn deferred(_tag: Hook, _id: u64) {
      refresh_all().await;
   }

   async fn discord_rewrite_response(
      _tag: Hook,
      _request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if !(200..300).contains(&status) {
         return None;
      }
      let text = body.text()?;
      STATE.with_borrow_mut(|state| {
         let named = state
            .edits
            .0
            .keys()
            .any(|id| text.contains(&format!("\"{id}\"")));
         if named && let Some(json) = body.json() {
            state.edits.rewrite(&json, current_user());
         }
      });
      None
   }

   fn menu_action_visible(_tag: Hook, target: MenuTarget, id: u64) -> bool {
      // Discord's own name editors could save a name filled in from the cache.
      target == MenuTarget::User && current_user() != Some(id)
   }

   async fn menu_action(_tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
      open_editor(id).await;
   }

   fn render(tag: Hook, id: u64) -> Option<Rendered> {
      let (color, tagged, text) = STATE.with_borrow(|state| {
         let edit = state.edits.0.get(&id)?;
         let tagged = tag == Hook::MessageTag && !edit.tag.is_empty();
         let text = tag_text(&edit.tag).filter(|_| tagged);
         Some((own_color(edit), tagged, text))
      })?;
      if color.is_none() && !tagged {
         return None;
      }
      let detail = Detail {
         name_color: color.as_deref(),
         hide_tag: tagged,
         ..Detail::default()
      };
      // Older hosts keep Discord's own tag beside the chosen one.
      let _ = call(
         Surface::Decorations.name(),
         DecorationsOp::Detail.name(),
         &detail.json(),
      );
      Some(Rendered {
         pieces: text
            .map(|text| {
               Piece {
                  text:  text.to_owned(),
                  color: None,
                  icons: Vec::new(),
               }
            })
            .into_iter()
            .collect(),
         tint:   None,
      })
   }

   fn surface_filter(
      _tag: Hook,
      _area: String,
      _kind: String,
      payload: String,
   ) -> Option<String> {
      let user = Value::parse(&payload)?.get("user")?.unsigned()?;
      (current_user() != Some(user))
         .then(|| format!("[{{\"id\":\"{EDIT_ROW}\",\"label\":\"Edit User\"}}]"))
   }

   async fn surface_event(_tag: Hook, _area: String, kind: String, payload: String) {
      if kind != ProfileKind::Pressed.name() {
         return;
      }
      let Some(payload) = Value::parse(&payload) else { return };
      let is = |key: &str, value: &str| {
         payload
            .get(key)
            .and_then(|found| found.text())
            .is_some_and(|found| found == value)
      };
      if is("what", "overflow")
         && is("id", EDIT_ROW)
         && let Some(user) = payload.get("user").and_then(|user| user.unsigned())
      {
         open_editor(user).await;
      }
   }

   async fn setting_pressed(key: String) {
      match key.as_str() {
         IMPORT => pictures::import().await,
         EXPORT => pictures::export().await,
         _ => {},
      }
   }

   async fn ui_event(tag: Hook, event: Event, _place: Place) {
      let asked = STATE.with_borrow_mut(|state| {
         let editor = state.editing.as_mut()?;
         let then = editor.event(tag, event)?;
         Some((editor.serial, editor.person.id, editor.result(), then))
      });
      let Some((serial, user, edit, then)) = asked else {
         return;
      };
      match then {
         Then::Close => drop(STATE.with_borrow_mut(|state| state.editing.take())),
         Then::Pick(tab) => pick(serial, tab).await,
         Then::Save { shop } => {
            let edit = match with_pictures(serial, edit) {
               Ok(edit) => edit,
               Err(()) => return,
            };
            drop(STATE.with_borrow_mut(|state| state.editing.take()));
            save(user, edit).await;
            toast("User edits saved.");
            if shop && let Err(err) = open_url("discord://-/shop") {
               write(Level::Warn, &format!("opening the shop: {}", err.name()));
            }
         },
         Then::Shop(sku) => {
            let worn = found(
               shop::product(&sku).await,
               "That shop item has no supported cosmetics.",
               "Could not load that shop item.",
            );
            deliver(serial, worn, false);
         },
         Then::Copy(id) => {
            let worn = found(
               shop::worn_by(&id, current_place().guild).await.map(Some),
               "That user has no equipped cosmetics to copy.",
               "Could not load that user's profile.",
            );
            deliver(serial, worn, true);
         },
      }
   }

   async fn command_with(tag: Hook, arguments: Vec<Argument>, _place: Place) -> Outcome {
      let Some(user) = user_of(&arguments) else {
         return Outcome::Reply("Pick someone to rename".to_owned());
      };
      if current_user() == Some(user) {
         return Outcome::Reply("Your own name can't be changed here".to_owned());
      }
      if tag == Hook::ResetCommand {
         let reply = if rename(user, String::new()).await.is_some() {
            "They show under their own name again"
         } else {
            "They had no name of yours"
         };
         return Outcome::Reply(reply.to_owned());
      }
      let name = arguments
         .iter()
         .find_map(|argument| {
            match &argument.value {
               Given::Text(text) => Some(text.as_str()),
               _ => None,
            }
         })
         .unwrap_or_default();
      let name = clean(name, NAME_MAX).unwrap_or_default();
      let reply = if name.is_empty() {
         "They show under their own name again".to_owned()
      } else {
         format!("You now see them as {name}")
      };
      rename(user, name).await;
      Outcome::Reply(reply)
   }
}
