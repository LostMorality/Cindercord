//! Port of Equicord's MessageNotifier by cassie and mochie.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/messageNotifier

use std::cell::RefCell;

use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      Field,
      FieldKind,
      define_page,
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
   ui::{
      current_place,
      notify,
      open_url,
   },
};
use sunbird_sdk::{
   Event,
   NoticesKind,
   NoticesOp,
   Surface,
   json_text,
};

/// An ordinary message, neither a reply nor one of Discord's own.
const DEFAULT: u64 = 0;
/// Notifications whose click still opens their message.
const KEPT: usize = 64;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "users",
      title = "Users",
      description = "Comma separated list of user ids to get message toasts for",
      default = ""
   )]
   users: String,
}

impl Options {
   /// Puts the page up, with the original's error under the field while an
   /// entry is no id.
   fn show(&self) {
      let mut fields = Self::specs()
         .into_iter()
         .map(|spec| {
            Field {
               key:         spec.key,
               title:       spec.title,
               description: spec.description,
               kind:        FieldKind::Basic(spec.kind),
            }
         })
         .collect::<Vec<_>>();
      fields.extend(self.invalid().map(|error| {
         Field {
            key:         "invalidUsers".to_owned(),
            title:       error,
            description: None,
            kind:        FieldKind::Notice(true),
         }
      }));
      define_page(&fields);
   }

   /// What is wrong with the list, if anything.
   fn invalid(&self) -> Option<String> {
      if self.users.is_empty() {
         return None;
      }
      self
         .users
         .split(',')
         .map(str::trim)
         .find(|entry| !entry.contains(|c: char| c.is_ascii_digit()))
         .map(|entry| format!("{entry} isn't a valid user id"))
   }
}

thread_local! {
   /// The error on the settings page.
   static ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Created,
   Pressed,
}

thread_local! {
   static CREATED: RefCell<Option<Subscription>> = const { RefCell::new(None) };
   static PRESSED: RefCell<Option<Listener>> = const { RefCell::new(None) };
   /// The links of the notifications shown, by their ids.
   static LINKS: RefCell<Vec<(u64, String)>> = const { RefCell::new(Vec::new()) };
   /// The messages told of last. Each comes once for every account that gets
   /// it, and others may come in between.
   static TOLD: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

async fn document(table: &str, key: String) -> Option<Value> {
   let query = format!("SELECT CAST(v AS TEXT) FROM {table} WHERE k = ? LIMIT 1");
   match sql(query, vec![key]).await {
      Ok(found) => {
         match found.rows.first()?.first()? {
            Cell::Text(text) => Value::parse(text),
            _ => None,
         }
      },
      Err(err) => {
         write(Level::Warn, &format!("reading {table}: {err}"));
         None
      },
   }
}

/// The nickname the account gave a friend, else their own names.
async fn name_of(id: u64, author: &Value) -> String {
   let nickname = document("relationships", format!("{id:020}"))
      .await
      .and_then(|friend| text(&friend, "nickname"));
   nickname
      .or_else(|| text(author, "global_name"))
      .or_else(|| text(author, "username"))
      .unwrap_or_default()
}

async fn location(guild: Option<u64>, channel: u64) -> String {
   let server = match guild {
      Some(guild) => {
         document("guilds", format!("{guild:020}"))
            .await
            .and_then(|server| {
               text(&server, "name").or_else(|| text(&server.get("properties")?, "name"))
            })
      },
      None => None,
   };
   let channel = document(
      "channels",
      format!("{:020}:{channel:020}", guild.unwrap_or(0)),
   )
   .await
   .and_then(|channel| text(&channel, "name"));
   match (server, channel) {
      (Some(server), Some(channel)) => format!("{server}#{channel}"),
      (Some(name), None) | (None, Some(name)) => name,
      (None, None) => "their dms".to_owned(),
   }
}

fn show(title: &str, body: &str, link: String) {
   let args = format!(
      r#"{{"title":{},"body":{}}}"#,
      json_text(title),
      json_text(body)
   );
   let Ok(shown) = call(Surface::Notices.name(), NoticesOp::Notify.name(), &args) else {
      notify(title, Some(body), false);
      return;
   };
   if let Some(id) = Value::parse(&shown).and_then(|shown| unsigned(&shown, "id")) {
      LINKS.with_borrow_mut(|links| {
         if links.len() >= KEPT {
            links.remove(0);
         }
         links.push((id, link));
      });
   }
}

/// Whether message `id` was not told of yet, which it is from now on.
fn first(id: u64) -> bool {
   TOLD.with_borrow_mut(|told| {
      if told.contains(&id) {
         return false;
      }
      if told.len() >= KEPT {
         told.remove(0);
      }
      told.push(id);
      true
   })
}

async fn heard(message: &Value) {
   let (Some(id), Some(channel), Some(author)) = (
      unsigned(message, "id"),
      unsigned(message, "channel_id"),
      message.get("author"),
   ) else {
      return;
   };
   if unsigned(message, "type").unwrap_or(DEFAULT) != DEFAULT
      || current_place().channel == Some(channel)
   {
      return;
   }
   let Some(user) = unsigned(&author, "id") else {
      return;
   };
   let users = Options::load().users;
   if !users
      .split(',')
      .any(|entry| entry.trim().parse() == Ok(user))
      || !first(id)
   {
      return;
   }
   let guild = unsigned(message, "guild_id");
   let title = format!("{} sent a message", name_of(user, &author).await);
   let body = format!("Click to jump to {}", location(guild, channel).await);
   let server = guild.map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
   show(
      &title,
      &body,
      format!("discord://-/channels/{server}/{channel}/{id}"),
   );
}

struct MessageNotifier;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, surfaces],
   description: "Get toasts for when chosen users send a message",
   version: "1.0.1",
   author: "cassie, mochie",
   min_sunbird: "2026.12.19.2012",
   tags: Hook,
   settings: Options,
)]
impl Plugin for MessageNotifier {
   async fn init() -> Result<(), String> {
      let created = subscribe(Hook::Created.into(), Event::MessageCreate.name(), Filter {
         channel: None,
         guild:   None,
         author:  None,
      })?;
      CREATED.set(Some(created));
      let pressed = listen(
         Hook::Pressed.into(),
         Surface::Notices.name(),
         NoticesKind::Pressed.name(),
         "null",
      );
      if let Err(err) = &pressed {
         write(Level::Warn, &format!("clicks do nothing: {}", err.name()));
      }
      PRESSED.set(pressed.ok());
      let options = Options::load();
      ERROR.set(options.invalid());
      options.show();
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      let error = options.invalid();
      if ERROR.replace(error.clone()) != error {
         options.show();
      }
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      heard(&payload.json()).await;
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      let Some(id) = Value::parse(&payload).and_then(|pressed| unsigned(&pressed, "id")) else {
         return;
      };
      let link = LINKS.with_borrow_mut(|links| {
         let at = links.iter().position(|(known, _)| *known == id)?;
         Some(links.remove(at).1)
      });
      if let Some(link) = link
         && let Err(err) = open_url(&link)
      {
         write(Level::Warn, &format!("opening a message: {}", err.name()));
      }
   }
}
