use std::{
   env,
   process::Command,
};

use base64::{
   Engine as _,
   engine::general_purpose::STANDARD,
};
use phoenix_runtime::{
   Chosen,
   Control,
   PluginState,
};
use plugin_harness::{
   Host,
   Paths,
   Session,
};
use serde_json::json;

const PLUGIN: &str = "steam-status-sync";
const AS: &str = "STEAM_STATUS_SYNC_HOST";

/// Runs `body` as each desktop client in a process of its own, as `scenario!`
/// does, but with the session itself, which takes any gateway event.
fn run(test: &str, body: impl FnOnce(&Session)) {
   if let Some(host) = env::var(AS).ok().and_then(|host| host.parse::<Host>().ok()) {
      let paths = Paths::from_env(host).expect("the paths are set");
      let session = Session::start(&paths, host, PLUGIN).expect("the plugin starts");
      if !matches!(session.state(), Ok(PluginState::Unsupported { .. })) {
         body(&session);
         assert!(matches!(session.state(), Ok(PluginState::On)), "the plugin stopped");
      }
      return;
   }
   let this = env::current_exe().expect("the test binary has a path");
   for host in Paths::hosts().expect("the events are set") {
      let ran = Command::new(&this)
         .args([
            &format!("steam_status_sync::{test}"),
            "--exact",
            "--include-ignored",
            "--nocapture",
         ])
         .env(AS, host.to_string())
         .output()
         .expect("the test binary starts");
      let passed = String::from_utf8_lossy(&ran.stdout).contains("1 passed");
      assert!(ran.status.success() && passed, "as {host}:\n{}", String::from_utf8_lossy(&ran.stderr));
   }
}

fn wrapped(number: u8, inside: &[u8]) -> Vec<u8> {
   let len = u8::try_from(inside.len()).expect("a short message");
   [&[number << 3 | 2, len], inside].concat()
}

/// A settings update with `status`, and `game` as whether the game shows.
fn update(session: &Session, kind: u8, status: &str, game: bool) {
   let game: &[u8] = if game { &[8, 1] } else { &[] };
   let inside = [wrapped(1, &wrapped(1, status.as_bytes())), wrapped(3, game)].concat();
   // A number and a text ahead of the status, as a full update has.
   let proto = [vec![8, 150, 1], wrapped(2, b"other"), wrapped(11, &inside)].concat();
   deliver(session, kind, &STANDARD.encode(proto));
}

fn deliver(session: &Session, kind: u8, proto: &str) {
   let frame = json!({
      "t": "USER_SETTINGS_PROTO_UPDATE",
      "d": {"settings": {"type": kind, "proto": proto}, "partial": true}
   });
   assert!(session.receive(&frame.to_string()).expect("the plugin settles"));
}

fn opened(session: &Session) -> Vec<String> {
   session
      .trace()
      .into_iter()
      .filter_map(|line| {
         Some(line.strip_prefix("open_url \"")?.strip_suffix('"')?.to_owned())
      })
      .collect()
}

fn set(session: &Session, key: &str, value: Chosen) {
   phoenix_runtime::set_setting(PLUGIN, key, value);
   session.wait().expect("the plugin settles");
}

#[test]
fn the_choices_are_the_originals() {
   run("the_choices_are_the_originals", |_| {
      let plugin = phoenix_runtime::plugins()
         .into_iter()
         .find(|plugin| plugin.name == PLUGIN)
         .expect("the plugin is listed");
      let labels = ["Online", "Away", "Invisible", "Offline (Disconnect Steam Chat)", "Disabled"];
      let picked = plugin
         .settings
         .iter()
         .map(|setting| {
            let value = match &setting.control {
               Control::Select { options, chosen } => {
                  assert!(options.iter().map(|option| option.label.as_str()).eq(labels));
                  chosen.clone()
               },
               Control::Switch(on) => on.to_string(),
               _ => panic!("{} is another kind of setting", setting.key),
            };
            (setting.key.clone(), value)
         })
         .collect::<Vec<_>>();
      assert_eq!(
         picked,
         [
            ("onlineStatus", "online"),
            ("idleStatus", "away"),
            ("dndStatus", "none"),
            ("invisibleStatus", "invisible"),
            ("goInvisibleIfActivityIsHidden", "false")
         ]
         .map(|(key, value)| (key.to_owned(), value.to_owned()))
      );
   });
}

#[test]
fn updates_without_a_status_open_nothing() {
   run("updates_without_a_status_open_nothing", |session| {
      for proto in ["", "!", "/////w==", "Wg==", "WgA=", &STANDARD.encode(wrapped(2, b"x"))] {
         deliver(session, 1, proto);
      }
      update(session, 2, "online", true);
      update(session, 1, "unknown", true);
      update(session, 1, "dnd", true);
      assert!(opened(session).is_empty(), "opened {:?}", opened(session));
   });
}

#[test]
fn each_status_sets_its_steam_status() {
   run("each_status_sets_its_steam_status", |session| {
      for status in ["online", "idle", "dnd", "invisible"] {
         update(session, 1, status, false);
      }
      set(session, "dndStatus", Chosen::Text("offline".to_owned()));
      update(session, 1, "dnd", true);
      assert_eq!(opened(session), [
         "steam://friends/status/online",
         "steam://friends/status/away",
         "steam://friends/status/invisible",
         "steam://friends/status/offline",
      ]);
   });
}

#[test]
fn a_hidden_game_goes_invisible_when_asked() {
   run("a_hidden_game_goes_invisible_when_asked", |session| {
      set(session, "goInvisibleIfActivityIsHidden", Chosen::Switch(true));
      update(session, 1, "online", true);
      update(session, 1, "online", false);
      update(session, 1, "dnd", false);
      assert_eq!(opened(session), [
         "steam://friends/status/online",
         "steam://friends/status/invisible",
         "steam://friends/status/invisible",
      ]);
   });
}
