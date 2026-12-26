use std::{
   env,
   process::Command,
};

use phoenix_runtime::Chosen;
use plugin_harness::{
   Host,
   Paths,
   Session,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const PLUGIN: &str = "reply-ping-control";
const HOST: &str = "REPLY_PING_CONTROL_HOST";
const ME: &str = "1";
const THEM: &str = "77";
const ALWAYS: &str = "alwaysPingOnReply";
const WHITELIST: &str = "replyPingWhitelist";
const BLACKLIST: &str = "replyPingBlacklist";

/// `scenario!`'s messages carry no reference and no mentions, so these tests run
/// the plugin on frames of their own, once per client in a process each.
fn each_client(test: &str, body: impl FnOnce(&Session)) {
   if let Some(host) = env::var(HOST).ok().and_then(|host| host.parse::<Host>().ok()) {
      let paths = Paths::from_env(host).unwrap_or_else(|err| panic!("{err}"));
      let session = Session::start(&paths, host, PLUGIN).unwrap_or_else(|err| panic!("{err}"));
      body(&session);
      return;
   }
   let hosts = Paths::hosts().unwrap_or_else(|err| panic!("{err}"));
   assert!(!hosts.is_empty(), "SUNBIRD_EVENTS has no <host>.events");
   for host in hosts {
      let ran = Command::new(env::current_exe().expect("the test binary has a path"))
         .args([
            &format!("reply_ping_control::{test}"),
            "--exact",
            "--nocapture",
            "--test-threads=1",
         ])
         .env(HOST, host.to_string())
         .output()
         .expect("the test binary starts");
      let (out, err) = (
         String::from_utf8_lossy(&ran.stdout),
         String::from_utf8_lossy(&ran.stderr),
      );
      assert!(ran.status.success(), "as {host}:\n{err}");
      assert!(out.contains("1 passed"), "as {host} nothing ran:\n{out}");
   }
}

fn user(id: &str) -> Value {
   json!({"id": id, "username": format!("user{id}"), "avatar": null, "discriminator": "0"})
}

fn message(from: &str, mentions: &[&str]) -> Value {
   json!({
      "id": "950",
      "channel_id": "5",
      "type": 0,
      "content": "hi",
      "author": user(from),
      "mentions": mentions.iter().map(|id| user(id)).collect::<Vec<_>>(),
   })
}

fn reply(from: &str, to: &str, mentions: &[&str]) -> Value {
   let mut reply = message(from, mentions);
   reply["type"] = json!(19);
   reply["message_reference"] = json!({"type": 0, "channel_id": "5", "message_id": "900"});
   reply["referenced_message"] = message(to, &[]);
   reply["referenced_message"]["id"] = json!("900");
   reply
}

fn shown(session: &Session, message: &Value) -> Value {
   while session.taken().is_some() {}
   let frame = json!({"t": "MESSAGE_CREATE", "d": message}).to_string();
   assert!(session.receive(&frame).expect("the plugin settles"));
   let taken = session.taken().expect("Discord takes the message");
   serde_json::from_str(&taken).expect("the plugin leaves a message")
}

fn mentions(session: &Session, message: &Value) -> Vec<String> {
   shown(session, message)["mentions"]
      .as_array()
      .expect("a message has mentions")
      .iter()
      .filter_map(|user| user["id"].as_str().map(str::to_owned))
      .collect()
}

fn set(session: &Session, key: &str, value: Chosen) {
   phoenix_runtime::set_setting(PLUGIN, key, value);
   session.wait().expect("the plugin settles");
}

fn text(value: &str) -> Chosen {
   Chosen::Text(value.to_owned())
}

#[test]
fn replies_to_me_do_not_ping_by_default() {
   each_client("replies_to_me_do_not_ping_by_default", |session| {
      assert_eq!(mentions(session, &reply(THEM, ME, &["8", ME, "9"])), ["8", "9"]);
      let quiet = reply(THEM, ME, &["8"]);
      assert_eq!(shown(session, &quiet), quiet);
   });
}

#[test]
fn other_messages_keep_their_mentions() {
   each_client("other_messages_keep_their_mentions", |session| {
      for always in [false, true] {
         set(session, ALWAYS, Chosen::Switch(always));
         for untouched in [
            message(THEM, &[ME]),
            message(THEM, &[]),
            reply(THEM, "8", &["8", ME]),
            reply(THEM, "8", &["8"]),
            reply(ME, ME, &[ME]),
            reply(ME, ME, &[]),
         ] {
            assert_eq!(shown(session, &untouched), untouched);
         }
      }
   });
}

#[test]
fn always_ping_adds_me_as_a_full_user_once() {
   each_client("always_ping_adds_me_as_a_full_user_once", |session| {
      set(session, ALWAYS, Chosen::Switch(true));
      let pinged = shown(session, &reply(THEM, ME, &["8"]));
      assert_eq!(pinged["mentions"], json!([user("8"), user(ME)]));
      assert_eq!(mentions(session, &reply(THEM, ME, &[ME, "8"])), [ME, "8"]);

      let mut bare = reply(THEM, ME, &[]);
      bare.as_object_mut().expect("an object").remove("mentions");
      assert_eq!(mentions(session, &bare), [ME]);
   });
}

#[test]
fn the_whitelist_pings_only_for_its_users() {
   each_client("the_whitelist_pings_only_for_its_users", |session| {
      set(session, WHITELIST, text("12, 77 ,"));
      assert_eq!(mentions(session, &reply(THEM, ME, &[])), [ME]);
      assert_eq!(mentions(session, &reply(THEM, ME, &[ME])), [ME]);
      assert!(mentions(session, &reply("7", ME, &[ME])).is_empty());
   });
}

#[test]
fn the_blacklist_wins_over_everything() {
   each_client("the_blacklist_wins_over_everything", |session| {
      set(session, ALWAYS, Chosen::Switch(true));
      set(session, WHITELIST, text("77"));
      set(session, BLACKLIST, text(" 77,13"));
      assert_eq!(mentions(session, &reply(THEM, ME, &[ME, "8"])), ["8"]);
      assert!(mentions(session, &reply(THEM, ME, &[])).is_empty());
      assert_eq!(mentions(session, &reply("8", ME, &[])), [ME]);
      set(session, BLACKLIST, text(""));
      assert_eq!(mentions(session, &reply(THEM, ME, &[])), [ME]);
   });
}

#[test]
fn a_reply_to_a_deleted_message_is_left_alone() {
   each_client("a_reply_to_a_deleted_message_is_left_alone", |session| {
      let mut mine = message(ME, &[]);
      mine["id"] = json!("900");
      shown(session, &mine);
      let mut deleted = reply(THEM, ME, &[ME]);
      deleted["referenced_message"] = Value::Null;
      assert_eq!(shown(session, &deleted), deleted);
   });
}

#[test]
fn a_reference_without_a_quote_finds_my_own_message() {
   each_client("a_reference_without_a_quote_finds_my_own_message", |session| {
      set(session, ALWAYS, Chosen::Switch(true));
      let mut forward = reply(THEM, ME, &[]);
      forward["type"] = json!(0);
      forward
         .as_object_mut()
         .expect("an object")
         .remove("referenced_message");
      assert!(mentions(session, &forward).is_empty());

      let mut mine = message(ME, &[]);
      mine["id"] = json!("900");
      shown(session, &mine);
      assert_eq!(shown(session, &forward)["mentions"], json!([user(ME)]));
   });
}

#[test]
fn odd_messages_pass_through_and_the_plugin_keeps_working() {
   each_client("odd_messages_pass_through_and_the_plugin_keeps_working", |session| {
      set(session, ALWAYS, Chosen::Switch(true));
      for (key, value) in [
         ("author", Value::Null),
         ("author", json!({"id": "not an id"})),
         ("message_reference", Value::Null),
         ("referenced_message", json!({"id": "900"})),
         ("referenced_message", json!("900")),
      ] {
         let mut odd = reply(THEM, ME, &["8"]);
         odd[key] = value;
         assert_eq!(shown(session, &odd), odd);
      }
      let mut unlisted = reply(THEM, ME, &[]);
      unlisted["mentions"] = Value::Null;
      assert_eq!(shown(session, &unlisted)["mentions"], json!([user(ME)]));
      assert_eq!(mentions(session, &reply(THEM, ME, &["8"])), ["8", ME]);
   });
}

#[test]
fn a_pin_notice_about_my_message_counts_as_a_reply() {
   each_client("a_pin_notice_about_my_message_counts_as_a_reply", |session| {
      let mut mine = message(ME, &[]);
      mine["id"] = json!("900");
      shown(session, &mine);
      let mut pin = message(THEM, &[]);
      pin["type"] = json!(6);
      pin["message_reference"] = json!({"channel_id": "5", "message_id": "900"});
      assert_eq!(shown(session, &pin), pin);
      set(session, WHITELIST, text(THEM));
      assert_eq!(mentions(session, &pin), [ME]);
      pin["message_reference"]["message_id"] = json!("901");
      assert!(mentions(session, &pin).is_empty());
   });
}

scenario!(greys_the_whitelist_out_while_every_reply_pings, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   app.offers(phoenix_runtime::Surface::SettingsPages);
   app.restart();

   let off = &app.field_looks()["replyPingWhitelist"]["off_while"];
   assert_eq!((&off["key"], &off["is"]), (&"alwaysPingOnReply".into(), &true.into()));

   app.turn(false);
   assert!(app.field_looks().is_null());
});
