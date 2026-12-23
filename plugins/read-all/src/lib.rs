use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::ui_handler;
use sunbird::plugin::{
   discord_write::mark_read,
   log::{
      Level,
      write,
   },
   stores::{
      self,
      sql,
   },
   types::Icon,
   ui::{
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      mount,
      toast,
   },
};
use sunbird_sdk::Slot;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "compact",
      title = "Compact button",
      description = "Show a small text button instead of a server list icon",
      default = false
   )]
   compact:               bool,
   #[setting(
      key = "includeMuted",
      title = "Include muted servers",
      description = "When off, muted servers are skipped",
      default = true
   )]
   include_muted:         bool,
   #[setting(
      key = "blacklistedGuildIds",
      title = "Blacklisted server IDs",
      description = "Comma-separated server IDs to skip",
      default = ""
   )]
   blacklisted_guild_ids: String,
   #[setting(
      key = "textOnly",
      title = "Text-only button",
      description = "Show the button as plain text, with no background",
      default = false
   )]
   text_only:             bool,
}

const DOUBLE_CHECK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-3.6 -3.6 31.2 31.2"><path fill="currentColor" d="M16.7 8.7a1 1 0 0 0-1.4-1.4l-3.26 3.24a1 1 0 0 0 1.42 1.42L16.7 8.7ZM3.7 11.3a1 1 0 0 0-1.4 1.4l4.5 4.5a1 1 0 0 0 1.4-1.4l-4.5-4.5Z"/><path fill="currentColor" d="M21.7 9.7a1 1 0 0 0-1.4-1.4L13 15.58l-3.3-3.3a1 1 0 0 0-1.4 1.42l4 4a1 1 0 0 0 1.4 0l8-8Z"/></svg>"#;

/// Holds the mount too, since dropping it removes the button.
struct ListButton {
   node:     Node,
   _mounted: Mounted,
}

thread_local! {
   static BUTTON: RefCell<Option<ListButton>> = const { RefCell::new(None) };
   static BUSY: Cell<bool> = const { Cell::new(false) };
}

fn look(options: &Options) -> Component {
   let text = options.compact || options.text_only;
   Component::Button(Button {
      label:    "Read All".to_owned(),
      icon:     (!text).then(|| Icon::Svg(DOUBLE_CHECK.to_owned())),
      style:    if options.text_only {
         ButtonStyle::Ghost
      } else if options.compact {
         ButtonStyle::Secondary
      } else {
         ButtonStyle::Icon
      },
      active:   false,
      disabled: false,
   })
}

fn plural(count: usize, word: &str) -> String {
   let ending = if count == 1 { "" } else { "s" };
   format!("{count} {word}{ending}")
}

/// The server, or `None` for a DM, of each channel with messages past its
/// read state or a mention in it. A channel's cached row can lag its read
/// state's `last_message_id`, and a channel never opened has no read state, so
/// it counts from when the account joined its server (a snowflake from
/// `joined_at_ms`).
const UNREAD: &str = "SELECT json_extract(CAST(c.v AS TEXT), '$.guild_id') FROM channels c LEFT \
                      JOIN read_states r ON r.k = substr(c.k, -20) LEFT JOIN guilds g ON g.k = \
                      substr(c.k, 1, 20) WHERE max(coalesce(CAST(json_extract(CAST(c.v AS TEXT), \
                      '$.last_message_id') AS INTEGER), CAST(json_extract(CAST(r.v AS TEXT), \
                      '$.last_message_id') AS INTEGER)), coalesce(CAST(json_extract(CAST(r.v AS \
                      TEXT), '$.last_message_id') AS INTEGER), CAST(json_extract(CAST(c.v AS \
                      TEXT), '$.last_message_id') AS INTEGER))) > \
                      coalesce(CAST(json_extract(CAST(r.v AS TEXT), '$.ack_message_id') AS \
                      INTEGER), (coalesce(json_extract(CAST(g.v AS TEXT), '$.joined_at_ms'), 0) - \
                      1420070400000) * 4194304) OR json_extract(CAST(r.v AS TEXT), \
                      '$.mention_count') > 0";

/// Servers muted until a time still to come, or for good.
const MUTED: &str = "SELECT k FROM user_guild_settings WHERE json_extract(CAST(v AS TEXT), \
                     '$.muted') = 1 AND coalesce(json_extract(CAST(v AS TEXT), \
                     '$.mute_config.end_time'), '9') > strftime('%Y-%m-%dT%H:%M:%S', 'now')";

fn id(cell: &stores::Cell) -> Option<u64> {
   match cell {
      stores::Cell::Text(text) => text.parse().ok(),
      stores::Cell::Integer(id) => u64::try_from(*id).ok(),
      _ => None,
   }
}

async fn ids(query: &str) -> Result<Vec<Option<u64>>, String> {
   let rows = sql(query.to_owned(), Vec::new()).await?;
   Ok(rows
      .rows
      .iter()
      .map(|row| row.first().and_then(id))
      .collect())
}

async fn read_all() -> Result<(), String> {
   let unread = ids(UNREAD).await?;
   let dms = unread.iter().filter(|server| server.is_none()).count();
   let mut servers = unread.into_iter().flatten().collect::<Vec<u64>>();
   servers.sort_unstable();
   servers.dedup();

   let options = Options::load();
   let blacklist = options
      .blacklisted_guild_ids
      .split(',')
      .filter_map(|id| id.trim().parse::<u64>().ok())
      .collect::<Vec<_>>();
   let muted_servers = if options.include_muted {
      Vec::new()
   } else {
      ids(MUTED).await?.into_iter().flatten().collect()
   };
   let blacklisted = servers.iter().filter(|id| blacklist.contains(id)).count();
   let eligible = servers
      .iter()
      .copied()
      .filter(|id| !blacklist.contains(id) && !muted_servers.contains(id))
      .collect::<Vec<_>>();
   let muted = servers.len() - blacklisted - eligible.len();

   let skipped = [(blacklisted, "blacklisted"), (muted, "muted")]
      .into_iter()
      .filter(|&(count, _)| count > 0)
      .map(|(count, why)| format!("{count} {why}"))
      .collect::<Vec<_>>()
      .join(", ");

   if eligible.is_empty() {
      if !skipped.is_empty() {
         toast(&format!("No servers marked as read ({skipped})"));
      } else if dms > 0 {
         toast(&format!(
            "No unread servers ({} left untouched)",
            plural(dms, "unread DM")
         ));
      } else {
         toast("No unread servers");
      }
      return Ok(());
   }

   let count = eligible.len();
   mark_read(eligible).await?;
   let suffix = if skipped.is_empty() {
      String::new()
   } else {
      format!(" ({skipped} skipped)")
   };
   toast(&format!(
      "Marked {} as read{suffix}",
      plural(count, "server")
   ));
   Ok(())
}

struct ReadAll;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_write, gateway],
   settings: Options,
   description: "Adds a button under Home in the server list that marks every server as read (Desktop)",
   version: "1.3.1-cc.1",
   author: "acasamit, toxin.zero",
)]
impl Plugin for ReadAll {
   async fn init() -> Result<(), String> {
      let node = Node::create(0, &look(&Options::load()))?;
      match mount(Slot::ServerList.name(), &node) {
         Ok(mounted) => {
            BUTTON.set(Some(ListButton {
               node,
               _mounted: mounted,
            }));
         },
         Err(err) => {
            write(
               Level::Info,
               &format!("read-all: no server list button: {}", err.name()),
            )
         },
      }
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      if !matches!(key, OptionsKey::TextOnly | OptionsKey::Compact) {
         return;
      }
      BUTTON.with_borrow(|button| {
         if let Some(button) = button
            && let Err(err) = button.node.update(&look(&options))
         {
            write(Level::Warn, &format!("read-all: button style: {}", err.name()));
         }
      });
   }

   async fn ui_event(_tag: u32, event: ui_handler::Event, _place: sunbird::plugin::types::Place) {
      if !matches!(event, ui_handler::Event::Press) || BUSY.replace(true) {
         return;
      }
      if let Err(err) = read_all().await {
         write(Level::Warn, &format!("read-all: {err}"));
         toast("Couldn't mark servers as read");
      }
      BUSY.set(false);
   }
}
