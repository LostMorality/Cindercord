use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::sleep,
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   tweaks::{
      Held,
      take,
   },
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
   Event,
   Tweak,
};

/// Discord's owner crown color, #F0B232.
const GOLD: u32 = 0xFFF0_B232;
const CROWN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5 18h14l1.6-10.2-4.9 3.7L12 4.5l-3.7 7-4.9-3.7L5 18zm0 1.5h14V21H5z"/></svg>"#;
/// How often the open server is checked, since the host sends no event when it
/// changes.
const PLACE_POLL_MS: u32 = 400;
/// After platform icons and tags, where Discord draws its own.
const CROWN_PRIORITY: i32 = 20;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "memberList",
      title = "Member list",
      description = "Show the crown next to the owner in the member list",
      default = true
   )]
   member_list:     bool,
   #[setting(
      key = "messageHeaders",
      title = "Message headers",
      description = "Also draw it next to the owner's name on their messages (Discord shows no \
                     crown there)",
      default = false
   )]
   message_headers: bool,
   #[setting(
      key = "minMembers",
      title = "Min server members",
      description = "Only draw it in servers with at least this many members, so small ones where \
                     Discord shows its own crown are left alone (0 for every server)",
      default = 0.0
   )]
   min_members:     f64,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   MemberList,
   MessageHeaders,
   Ready,
   Guild,
   GuildUpdate,
   GuildLeave,
   Watch,
}

#[derive(Clone, Copy, Default)]
struct Guild {
   owner:   Option<u64>,
   members: Option<u64>,
}

#[derive(Default)]
struct State {
   guilds:      HashMap<u64, Guild>,
   current:     Option<u64>,
   min_members: u64,
   /// Discord's own crown is forced, so the member list needs no drawn one.
   native:      bool,
   members:     Option<Decorator>,
   headers:     Option<Decorator>,
   hooks:       Vec<Subscription>,
}

impl State {
   fn invalidate(&self) {
      for decorator in [&self.members, &self.headers].into_iter().flatten() {
         decorator.invalidate(None);
      }
   }

   fn show(&mut self, place: Hook, enabled: bool) {
      let (slot, decoration) = match place {
         Hook::MemberList => (&mut self.members, Decoration::MemberName),
         _ => (&mut self.headers, Decoration::AuthorName),
      };
      if !enabled {
         *slot = None;
      } else if slot.is_none() {
         match decorate(place.into(), decoration.name(), CROWN_PRIORITY) {
            Ok(decorator) => {
               if place == Hook::MemberList {
                  let _ = decorator.set_owner_crown(true);
               }
               *slot = Some(decorator);
            },
            Err(err) => {
               write(
                  Level::Warn,
                  &format!("no crowns at {}: {}", decoration.name(), err.name()),
               );
            },
         }
      }
   }

   /// Takes a guild object as Discord sends it, with the owner at the top level
   /// or under `properties`. Fields the object lacks keep what was known.
   fn read_guild(&mut self, json: &Value) -> Option<u64> {
      let id = json.get("id")?.unsigned()?;
      let props = json.get("properties");
      let owner = props
         .as_ref()
         .and_then(|props| props.get("owner_id"))
         .or_else(|| json.get("owner_id"))
         .and_then(|owner| owner.unsigned())
         .filter(|&owner| owner != 0);
      let members = json
         .get("member_count")
         .or_else(|| json.get("approximate_member_count"))
         .and_then(|count| count.unsigned());
      let entry = self.guilds.entry(id).or_default();
      if owner.is_some() {
         entry.owner = owner;
      }
      if members.is_some() {
         entry.members = members;
      }
      Some(id)
   }

   fn owner_here(&self, user: u64) -> bool {
      let Some(guild) = self.current.and_then(|id| self.guilds.get(&id)) else {
         return false;
      };
      guild.owner == Some(user)
         && (self.min_members == 0 || guild.members.is_some_and(|count| count >= self.min_members))
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   /// The client's own crown in large servers, held while enabled.
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

fn min_members(raw: f64) -> u64 {
   if !raw.is_finite() || raw <= 0.0 {
      return 0;
   }
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "positive and clamped first"
   )]
   let count = raw.round().min(1_000_000.0) as u64;
   count
}

/// A cache key's id: the last `:` part, zero padded.
fn key_id(cell: &Cell) -> Option<u64> {
   let text = match cell {
      Cell::Text(text) => text.clone(),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok()?,
      Cell::Integer(value) => return u64::try_from(*value).ok(),
      _ => return None,
   };
   text.rsplit(':').next()?.parse().ok()
}

fn cell_u64(cell: &Cell) -> Option<u64> {
   match cell {
      Cell::Integer(value) => u64::try_from(*value).ok(),
      Cell::Real(value) if value.is_finite() && *value >= 0.0 => {
         #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a non-negative whole count"
         )]
         let count = *value as u64;
         Some(count)
      },
      Cell::Text(text) => text.parse().ok(),
      _ => None,
   }
}

/// Owners and sizes of the servers the client has cached, before the gateway
/// sends them.
async fn seed_from_cache() {
   let query = "SELECT k, COALESCE(json_extract(CAST(v AS TEXT), '$.properties.owner_id'), \
                json_extract(CAST(v AS TEXT), '$.owner_id')), COALESCE(json_extract(CAST(v AS \
                TEXT), '$.member_count'), json_extract(CAST(v AS TEXT), \
                '$.properties.member_count')) FROM guilds";
   let rows = match sql(query.to_owned(), Vec::new()).await {
      Ok(rows) => rows,
      Err(err) => {
         write(
            Level::Warn,
            &format!("could not read cached servers: {err}"),
         );
         return;
      },
   };
   STATE.with_borrow_mut(|state| {
      for row in &rows.rows {
         let [key, owner, members] = row.as_slice() else {
            continue;
         };
         let Some(id) = key_id(key) else {
            continue;
         };
         let entry = state.guilds.entry(id).or_default();
         if entry.owner.is_none() {
            entry.owner = cell_u64(owner).filter(|&owner| owner != 0);
         }
         if entry.members.is_none() {
            entry.members = cell_u64(members);
         }
      }
      state.invalidate();
   });
}

fn unavailable(json: &Value) -> bool {
   json.get("unavailable").and_then(|flag| flag.boolean()) == Some(true)
}

/// Holds Discord's own crown in large servers when `wanted`, and whether it is
/// held. Discord shows that one in the member list only, so message headers
/// still get a drawn crown.
fn hold_native(wanted: bool) -> bool {
   if !wanted {
      return HELD.with_borrow(Option::is_some);
   }
   if HELD.with_borrow(Option::is_some) {
      return true;
   }
   match take(Tweak::ForceOwnerCrown.name()) {
      Ok(held) => {
         HELD.set(Some(held));
         true
      },
      Err(err) => {
         write(
            Level::Info,
            &format!("drawing the crown itself: {}", err.name()),
         );
         false
      },
   }
}

struct ForceOwnerCrown;

#[sunbird_sdk::plugin(
   grants: [gateway],
   description: "Force the owner crown next to usernames even if the server is large.",
   version: "0.1.2",
   author: "Cindercord",
   tags: Hook,
   settings: Options,
)]
impl Plugin for ForceOwnerCrown {
   async fn init() -> Result<(), String> {
      let options = Options::load();
      let native = hold_native(options.member_list);
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = Vec::new();
      for (hook, event) in [
         (Hook::Ready, Event::Ready.name()),
         (Hook::Guild, Event::GuildCreate.name()),
         (Hook::GuildUpdate, "GUILD_UPDATE"),
         (Hook::GuildLeave, Event::GuildDelete.name()),
      ] {
         match subscribe(hook.into(), event, all) {
            Ok(subscription) => hooks.push(subscription),
            Err(err) => write(Level::Warn, &format!("{event} is not tracked: {err:?}")),
         }
      }
      STATE.with_borrow_mut(|state| {
         state.hooks = hooks;
         state.native = native;
         state.min_members = min_members(options.min_members);
         state.current = current_place().guild;
         state.show(Hook::MemberList, options.member_list && !native);
         state.show(Hook::MessageHeaders, options.message_headers);
      });
      sunbird::plugin::host::defer(Hook::Watch.into(), 0);
      Ok(())
   }

   async fn deferred(_tag: Hook, _id: u64) {
      seed_from_cache().await;
      loop {
         let guild = current_place().guild;
         STATE.with_borrow_mut(|state| {
            if state.current != guild {
               state.current = guild;
               // Decorations are kept per user, and the same user can own one
               // server and not the next.
               state.invalidate();
            }
         });
         sleep(PLACE_POLL_MS).await;
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let json = payload.json();
      STATE.with_borrow_mut(|state| {
         match tag {
            Hook::Ready => {
               if let Some(guilds) = json.get("guilds")
                  && guilds.kind() == Kind::Array
               {
                  for guild in guilds.items() {
                     state.read_guild(&guild);
                  }
               }
               state.invalidate();
            },
            Hook::Guild | Hook::GuildUpdate => {
               if state
                  .read_guild(&json)
                  .is_some_and(|id| state.current == Some(id))
               {
                  state.invalidate();
               }
            },
            Hook::GuildLeave if !unavailable(&json) => {
               if let Some(id) = json.get("id").and_then(|id| id.unsigned()) {
                  state.guilds.remove(&id);
               }
            },
            _ => {},
         }
      });
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      if !STATE.with_borrow(|state| state.owner_here(id)) {
         return None;
      }
      Some(Rendered {
         pieces: vec![Piece {
            text:  "\u{1F451}".to_owned(),
            color: Some(GOLD),
            icons: vec![Glyph {
               art:   GlyphArt::Svg(CROWN.to_owned()),
               color: Some(GOLD),
               uri:   None,
            }],
         }],
         tint:   None,
      })
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      STATE.with_borrow_mut(|state| {
         match key {
            OptionsKey::MemberList => {
               if !options.member_list {
                  HELD.set(None);
               }
               state.native = hold_native(options.member_list);
               state.show(Hook::MemberList, options.member_list && !state.native);
            },
            OptionsKey::MessageHeaders => state.show(Hook::MessageHeaders, options.message_headers),
            OptionsKey::MinMembers => {
               state.min_members = min_members(options.min_members);
               state.invalidate();
            },
         }
      });
   }
}
