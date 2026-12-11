use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::ui_handler;
use sunbird::plugin::{
   discord_write::command,
   json::Value,
   types::Icon,
   log::{
      Level,
      write,
   },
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
}

#[derive(sunbird_sdk::ToJson)]
struct Args {
   guild_ids: Vec<String>,
}

#[derive(sunbird_sdk::ToJson)]
struct GuildArg {
   guild_id: String,
}

const DOUBLE_CHECK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" d="M16.7 7.3a1 1 0 0 1 0 1.4l-8 8a1 1 0 0 1-1.4 0l-4-4a1 1 0 1 1 1.4-1.4L8 14.58l7.3-7.3a1 1 0 0 1 1.4 0Z"/><path fill="currentColor" d="M21.7 7.3a1 1 0 0 1 0 1.4l-8 8a1 1 0 0 1-1.4 0l-1.5-1.5a1 1 0 1 1 1.4-1.4l.8.8 7.3-7.3a1 1 0 0 1 1.4 0Z"/></svg>"#;

struct Mount {
   node:     Node,
   _mounted: Mounted,
}

thread_local! {
   static BUTTON: RefCell<Option<Mount>> = const { RefCell::new(None) };
   static BUSY: Cell<bool> = const { Cell::new(false) };
}

fn look(compact: bool) -> Component {
   Component::Button(Button {
      label:    "Read All".to_owned(),
      icon:     (!compact).then(|| Icon::Svg(DOUBLE_CHECK.to_owned())),
      style:    if compact { ButtonStyle::Secondary } else { ButtonStyle::Icon },
      active:   false,
      disabled: false,
   })
}

fn plural(count: usize, word: &str) -> String {
   let ending = if count == 1 { "" } else { "s" };
   format!("{count} {word}{ending}")
}

async fn is_muted(guild_id: &str) -> Result<bool, String> {
   let args = GuildArg {
      guild_id: guild_id.to_owned(),
   }
   .to_json();
   let raw = command("guild_mute_settings".to_owned(), args).await?;
   let state = Value::parse(&raw)
      .ok_or("mute settings are not JSON")?
      .get("state");
   let flag = |name: &str| {
      state
         .as_ref()
         .and_then(|state| state.get(name))
         .and_then(|value| value.boolean())
   };
   Ok(flag("muted") == Some(true) && flag("expired") != Some(true))
}

async fn read_all() -> Result<(), String> {
   // `list_unread_channels` leaves out muted channels and servers, pinged or
   // not, so it cannot say which servers to mark.
   let options = Options::load();
   let raw = command("list_guilds".to_owned(), "{}".to_owned()).await?;
   let servers = Value::parse(&raw)
      .ok_or("servers are not JSON")?
      .items()
      .into_iter()
      .filter(|server| {
         // Muted servers and channels never show as unread here, so with
         // them included every server is a candidate.
         if options.include_muted {
            return true;
         }
         let unread = server.get("unread").and_then(|unread| unread.boolean()) == Some(true);
         unread
            || server
               .get("mentions")
               .and_then(|mentions| mentions.unsigned())
               .is_some_and(|mentions| mentions > 0)
      })
      .filter_map(|server| server.get("id")?.text())
      .collect::<Vec<String>>();

   let raw = command("list_unread_channels".to_owned(), "{}".to_owned()).await?;
   let dms = Value::parse(&raw)
      .ok_or("unread channels are not JSON")?
      .items()
      .iter()
      .filter(|entry| {
         entry
            .get("guild_id")
            .and_then(|id| id.text())
            .is_none_or(|id| id.is_empty())
      })
      .count();

   let blacklist = options
      .blacklisted_guild_ids
      .split(',')
      .map(str::trim)
      .filter(|id| !id.is_empty())
      .collect::<Vec<_>>();
   let candidates = servers
      .iter()
      .filter(|id| !blacklist.contains(&id.as_str()))
      .cloned()
      .collect::<Vec<_>>();
   let blacklisted = servers.len() - candidates.len();

   let mut eligible = Vec::with_capacity(candidates.len());
   for guild_id in candidates {
      if options.include_muted || !is_muted(&guild_id).await? {
         eligible.push(guild_id);
      }
   }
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
   command(
      "ack_guilds".to_owned(),
      Args {
         guild_ids: eligible,
      }
      .to_json(),
   )
   .await?;
   let suffix = if skipped.is_empty() {
      String::new()
   } else {
      format!(" ({skipped} skipped)")
   };
   if options.include_muted {
      toast(&format!("Marked every server as read{suffix}"));
   } else {
      toast(&format!(
         "Marked {} as read{suffix}",
         plural(count, "server")
      ));
   }
   Ok(())
}

struct ReadAll;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_write],
   settings: Options,
   description: "Adds a button under Home in the server list that marks every server as read (Desktop)",
   version: "1.2.0",
   author: "acasamit, toxin.zero",
)]
impl Plugin for ReadAll {
   async fn init() -> Result<(), String> {
      let node = Node::create(0, &look(Options::load().compact))?;
      match mount(Slot::ServerList.name(), &node) {
         Ok(mounted) => {
            BUTTON.set(Some(Mount {
               node,
               _mounted: mounted,
            }))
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

   async fn setting_changed(_key: OptionsKey, options: Options) {
      BUTTON.with_borrow(|button| {
         if let Some(button) = button {
            let _ = button.node.update(&look(options.compact));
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
