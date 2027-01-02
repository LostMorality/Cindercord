use phoenix_runtime::{
   Chosen,
   Decoration,
};
use plugin_harness::{
   App,
   Event,
   Host,
   Message,
   scenario,
};
use serde_json::json;

/// What the logger draws under message `id`, wherever this client takes it.
fn under(app: &App, id: u64) -> Vec<String> {
   [
      Decoration::MessageContentMarkup,
      Decoration::MessageContent,
      Decoration::MessageEdits,
   ]
   .into_iter()
   .flat_map(|spot| app.decorations(spot, id))
   .map(|rendered| rendered.text())
   .collect()
}

scenario!(saves_new_edits_and_keeps_unchanged_history, |app| {
   app.setting("keepAcrossRestarts").switch(true);
   for id in [900, 901] {
      let _ = app.receive(Event::MessageCreate, &Message::new(id).saying("first"));
      let _ = app.receive(Event::MessageUpdate, &Message::new(id).saying("second"));
   }
   let _ = app.receive(Event::MessageUpdate, &Message::new(900).saying("third"));
   app.restart();
   let changed = under(app, 900).join("");
   assert!(changed.contains("first") && changed.contains("second"));
   assert!(under(app, 901).iter().any(|text| text.contains("first")));
});

scenario!(
   marks_what_an_edit_changed_until_its_row_turns_it_off,
   |app| {
      let _ = app.receive(
         Event::MessageCreate,
         &Message::new(900).saying("see you soon"),
      );
      let edited = Message::new(900).saying("see you later");
      let _ = app.receive(Event::MessageUpdate, &edited);
      let (enable, disable) = (
         app.action_labeled("Enable Diff View"),
         app.action_labeled("Disable Diff View"),
      );
      assert!(!enable.shown_on(&edited) && !disable.shown_on(&edited));
      assert!(!under(app, 900).join("").contains("later"));

      app.setting("showEditDiffs").switch(true);
      assert!(!enable.shown_on(&edited) && disable.shown_on(&edited));
      assert!(
         under(app, 900)
            .join("")
            .contains("see you [-soon-]{+later+}")
      );

      let runs = |app: &App| {
         let drawn = app.decorations(Decoration::MessageEdits, 900).remove(0).detail;
         let read = |runs: Vec<phoenix_runtime::Run>| {
            runs
               .into_iter()
               .map(|run| (run.text, run.color))
               .collect::<Vec<_>>()
         };
         (
            drawn.versions.into_iter().map(read).collect::<Vec<_>>(),
            read(drawn.current),
         )
      };
      let (kept, gone, new) = (
         ("see you ".to_owned(), None),
         ("soon".to_owned(), Some("#f47068".to_owned())),
         ("later".to_owned(), Some("#85e89d".to_owned())),
      );
      assert_eq!(runs(app), (
         vec![vec![kept.clone(), gone.clone(), new.clone()]],
         Vec::new()
      ));
      app.setting("separatedDiffs").switch(true);
      assert_eq!(runs(app), (vec![vec![kept.clone(), gone]], vec![kept, new]));
      app.setting("separatedDiffs").switch(false);

      disable.press(&edited);
      assert!(enable.shown_on(&edited) && !disable.shown_on(&edited));
      assert!(!under(app, 900).join("").contains("later"));

      enable.press(&edited);
      assert!(under(app, 900).join("").contains("{+later+}"));
   }
);

scenario!(keeps_a_message_a_placeholder_reuses_the_id_of, |app| {
   assert!(app.receive(Event::MessageCreate, &Message::new(900).saying("secret")).is_some());

   let placeholder = Message::new(901).saying("** **").nonce(900).silent();
   assert!(app.receive(Event::MessageCreate, &placeholder).is_none());
   assert!(app.receive(Event::MessageDelete, &Message::new(901)).is_none());
   let _ = app.receive(Event::MessageDelete, &Message::new(900));

   assert!(under(app, 900).iter().any(|text| text.starts_with("Silently deleted")));
   assert!(app.toasts().iter().any(|toast| toast.contains("silent delete")));
});

scenario!(drops_a_placeholder_for_a_message_it_never_saw, |app| {
   // A 2018 snowflake, long before the send.
   let placeholder = Message::new(901).saying("*_~`").nonce(100_000_000_000 << 22).silent();
   assert!(app.receive(Event::MessageCreate, &placeholder).is_none());
});

scenario!(keeps_ordinary_and_switched_off_sends, |app| {
   assert!(app.receive(Event::MessageCreate, &Message::new(900).saying("secret")).is_some());
   // Text after a stale nonce is a real message, not a placeholder.
   let old = Message::new(902).saying("hi").nonce(100_000_000_000 << 22).silent();
   assert!(app.receive(Event::MessageCreate, &old).is_some());

   app.setting("blockSilent").switch(false);
   let placeholder = Message::new(901).saying("** **").nonce(900).silent();
   assert!(app.receive(Event::MessageCreate, &placeholder).is_some());
   let _ = app.receive(Event::MessageDelete, &Message::new(900));
   assert!(under(app, 900).iter().all(|text| !text.starts_with("Silently")));
});

// The external plugin pin can still be the JSON-only version during rollout.
fn uses_database() -> bool {
   let logger = phoenix_runtime::plugins()
      .into_iter()
      .find(|plugin| plugin.name == "message-logger")
      .unwrap();
   if logger
      .header
      .version
      .as_deref()
      .is_some_and(|version| version.starts_with("0.4.") || version.starts_with("0.5."))
   {
      return false;
   }
   assert!(logger.permissions.contains(&phoenix_runtime::permissions::Permission::Database));
   true
}

fn legacy() -> String {
   let row = |id: u64, text: &str| {
      serde_json::json!({
         "id": id, "channel": 1, "author": 2, "content": "after", "attachments": [],
         "changes": [{"text": text, "removed": false, "at": 1}],
      })
   };
   serde_json::json!({"history:1": [row(900, "initial")], "history:3": [row(900, "other")]})
      .to_string()
}

scenario!(
   migrates_edit_history_and_expires_old_rows,
   storage = Some(&legacy()),
   settings = &[
      ("keepAcrossRestarts", Chosen::Switch(true)),
      ("daysToKeep", Chosen::Number(0.0))
   ],
   |app| {
      if !uses_database() {
         return;
      }
      assert!(under(app, 900).join("").contains("initial"));
      app.restart();
      assert!(under(app, 900).join("").contains("initial"));
      app.accounts(3, false);
      let other = under(app, 900).join("");
      assert!(other.contains("other") && !other.contains("initial"));
      app.setting("daysToKeep").number(1.0);
      app.setting("daysToKeep").number(0.0);
      app.accounts(1, false);
      app.restart();
      assert!(under(app, 900).is_empty());
   }
);

scenario!(keeps_history_past_the_old_row_and_byte_limits, |app| {
   if !uses_database() {
      return;
   }
   app.setting("keepAcrossRestarts").switch(true);
   app.setting("daysToKeep").number(0.0);
   let text = "x".repeat(1900);
   for id in 1000..1530 {
      let _ = app.receive(Event::MessageCreate, &Message::new(id).saying(&text));
      let _ = app.receive(Event::MessageUpdate, &Message::new(id).saying("changed"));
   }
   app.restart();
   for id in [1000, 1529] {
      assert!(under(app, id).join("").contains(&text));
   }
   app.pick(0);
   app.setting("clearSaved").press();
   app.restart();
   assert!(under(app, 1000).is_empty());
   assert!(under(app, 1150).is_empty());
});

scenario!(turning_off_storage_erases_unloaded_history, |app| {
   app.setting("keepAcrossRestarts").switch(true);
   let _ = app.receive(Event::MessageCreate, &Message::new(900).saying("old"));
   let _ = app.receive(Event::MessageUpdate, &Message::new(900).saying("new"));
   app.restart();
   app.setting("keepAcrossRestarts").switch(false);
   app.restart();
   app.setting("keepAcrossRestarts").switch(true);
   app.restart();
   assert!(under(app, 900).is_empty());
});

scenario!(
   retains_the_original_when_a_legacy_row_is_malformed,
   storage = Some(
      r#"{"history:1":[{"id":900,"content":"one","changes":[{"text":"zero","removed":false,"at":1}],"attachments":[]},{"id":901,"changes":"bad"}]}"#
   ),
   settings = &[
      ("keepAcrossRestarts", Chosen::Switch(true)),
      ("daysToKeep", Chosen::Number(0.0))
   ],
   |app| {
      if !uses_database() {
         return;
      }
      assert!(under(app, 900).is_empty());
      app.restart();
      assert!(under(app, 900).is_empty());
      let path = phoenix_runtime::state()
         .unwrap()
         .storage_path("message-logger");
      let original = std::fs::read_to_string(path).unwrap();
      assert!(original.contains("history:1") && original.contains("zero"));
   }
);

scenario!(an_edit_before_the_first_draw_keeps_older_edits, |app| {
   if !uses_database() {
      return;
   }
   app.setting("keepAcrossRestarts").switch(true);
   let _ = app.receive(Event::MessageCreate, &Message::new(900).saying("first"));
   let _ = app.receive(Event::MessageUpdate, &Message::new(900).saying("second"));
   app.restart();
   let _ = app.receive(Event::MessageUpdate, &Message::new(900).saying("third"));
   app.restart();
   let history = under(app, 900).join("");
   assert!(history.contains("first") && history.contains("second"));
});

scenario!(logs_list_and_clear_history_only_on_disk, |app| {
   let open = || {
      app.setting("openLogs").press();
      app.page().pick(0, "1");
      app.page().texts().join("\n")
   };
   let press = |label: &str| {
      let page = app.page();
      let at = page
         .buttons()
         .iter()
         .position(|each| *each == label)
         .unwrap();
      page.press(at);
   };
   app.setting("keepAcrossRestarts").switch(true);
   for id in 900..1150 {
      let _ = app.receive(
         Event::MessageCreate,
         &Message::new(id).saying(&format!("old {id}.")),
      );
      let _ = app.receive(Event::MessageUpdate, &Message::new(id).saying("new"));
   }
   app.restart();
   app.setting("messagesToDisplayAtOnceInLogs").number(1000.0);
   let all = open();
   assert!(
      (900..1150).all(|id| all.contains(&format!("old {id}."))),
      "{all}"
   );

   app.page().type_text(0, "message:900");
   app.pick(0);
   press("Clear Visible Logs");
   app.page().type_text(0, "");
   assert!(!app.page().texts().join("").contains("old 900."));
   app.restart();
   let left = open();
   assert!(
      !left.contains("old 900.") && left.contains("old 901."),
      "{left}"
   );

   app.pick(0);
   press("Clear All Logs");
   app.restart();
   assert!(!open().contains("old "));
});

/// The files of message `id` drawn as taken off, by id and by place.
fn taken_off(app: &App, id: u64) -> Vec<u64> {
   app.decorations(Decoration::MessageMedia, id)
      .into_iter()
      .flat_map(|drawn| drawn.detail.only)
      .collect()
}

scenario!(
   a_file_taken_off_stays_marked_until_the_message_is_read_anew,
   |app| {
      if !matches!(app.host(), Host::Windows) {
         return;
      }
      let message = |files: &[u64], edited: Option<&str>| {
         let files = files
            .iter()
            .map(|id| json!({ "id": id.to_string(), "filename": format!("{id}.png") }))
            .collect::<Vec<_>>();
         json!({
            "id": "900", "channel_id": "1", "content": "look", "flags": 0, "embeds": [],
            "timestamp": "2026-12-01T10:00:00.000000+00:00", "edited_timestamp": edited,
            "author": { "id": "77", "username": "ann" }, "attachments": files,
         })
         .to_string()
      };
      app.gateway_json(Event::MessageCreate, &message(&[7001, 7002], None));
      let first = "2026-12-01T10:01:00.000000+00:00";
      app.gateway_json(Event::MessageUpdate, &message(&[7001], Some(first)));
      assert_eq!(taken_off(app, 900), [7002, 1]);

      // An edit it missed put another file in that place.
      let second = "2026-12-01T10:02:00.000000+00:00";
      app.gateway_json(Event::MessageCreate, &message(&[7001, 7003], Some(second)));
      assert!(taken_off(app, 900).is_empty());
   }
);

scenario!(an_import_keeps_which_files_were_taken_off, |app| {
   const FILE: &str = r#"{"messages":[
      {"message_id":"1318000000000000001","channel_id":"5","author_id":"7","status":"EDITED",
       "content":"look","edit_history":[{"content":"b.png","removed":true,"at":1734296200000}],
       "removed_attachments":[{"id":"7001","filename":"a.png"},{"id":"7002","filename":"b.png"}],
       "message":{"id":"1318000000000000001","channel_id":"5","content":"look",
         "timestamp":"2024-12-15T20:55:30.123Z","embeds":[],
         "attachments":[{"id":"7001","filename":"a.png"},
                        {"id":"7002","filename":"b.png","deleted":true}],
         "author":{"id":"7","username":"ann"}}}
   ]}"#;
   if !uses_database() || !matches!(app.host(), Host::Windows) {
      return;
   }
   app.setting("daysToKeep").number(0.0);
   app.setting("keepAcrossRestarts").switch(true);
   let path = std::env::temp_dir().join(format!("sunbird-files-{}.json", std::process::id()));
   std::fs::write(&path, FILE).unwrap();
   app.pick_path(&path);
   app.setting("importLogs").press();
   std::fs::remove_file(&path).unwrap();
   assert_eq!(taken_off(app, 1_318_000_000_000_000_001), [7002, 1]);
});

scenario!(imports_the_originals_export, |app| {
   const FILE: &str = r#"{"messages":[
      {"message_id":"1318000000000000001","channel_id":"5","status":"DELETED","message":{
         "id":"1318000000000000001","channel_id":"5","guildId":"6","content":"gone",
         "timestamp":"2024-12-15T20:55:30.123Z","deleted":true,
         "deletedTimestamp":"2024-12-15T15:56:00.000-05:00","attachments":[],"embeds":[],
         "author":{"id":"7","username":"ann","globalName":"Ann","avatar":null}}},
      {"message_id":"1318000000000000002","channel_id":"5","status":"EDITED","message":{
         "id":"1318000000000000002","channel_id":"5","content":"after",
         "timestamp":"2024-12-15T20:55:31.000Z","attachments":[],"embeds":[],
         "editHistory":[{"content":"before","timestamp":"2024-12-15T20:57:00.000Z"}],
         "author":{"id":"8","username":"bob"}}},
      {"message_id":"nothing"},
      {"message_id":"3","message":{"id":"3","timestamp":"never","editHistory":"no"}}
   ]}"#;
   if !uses_database() {
      return;
   }
   let path = std::env::temp_dir().join(format!("sunbird-logs-{}.json", std::process::id()));
   std::fs::write(&path, FILE).unwrap();
   app.setting("daysToKeep").number(0.0);

   // Nothing to put them in.
   app.pick_path(&path);
   app.setting("importLogs").press();
   assert!(
      app.toasts()
         .iter()
         .any(|toast| toast == "Turn on Save Messages first")
   );

   app.setting("keepAcrossRestarts").switch(true);
   app.setting("importLogs").press();
   assert!(
      app.toasts()
         .iter()
         .any(|toast| toast == "Successfully imported 2 logs")
   );
   // The same file again adds nothing.
   app.pick_path(&path);
   app.setting("importLogs").press();
   std::fs::remove_file(&path).unwrap();
   assert!(
      app.toasts()
         .iter()
         .any(|toast| toast.contains("are here already"))
   );

   app.restart();
   app.setting("openLogs").press();
   let deleted = app.page().texts().join("\n");
   assert!(
      deleted.contains("Ann") && deleted.contains("gone"),
      "{deleted}"
   );
   app.page().pick(0, "1");
   let edited = app.page().texts().join("\n");
   assert!(
      ["bob", "before", "after"]
         .iter()
         .all(|text| edited.contains(text)),
      "{edited}"
   );
   app.page().type_text(0, "from:bo !has:link");
   assert!(app.page().texts().contains(&"after"));
   app.page().type_text(0, "!from:bo");
   assert!(!app.page().texts().contains(&"after"));
});

scenario!(
   saves_only_the_newest_logs_and_clears_them_on_restart,
   |app| {
      if !uses_database() {
         return;
      }
      let listed = || {
         app.setting("openLogs").press();
         app.page().pick(0, "1");
         app.page().texts().join("\n")
      };
      app.setting("keepAcrossRestarts").switch(true);
      app.setting("messageLimit").number(2.0);
      for id in 900..905 {
         let _ = app.receive(
            Event::MessageCreate,
            &Message::new(id).saying(&format!("old {id}.")),
         );
         let _ = app.receive(Event::MessageUpdate, &Message::new(id).saying("new"));
      }
      app.restart();
      let left = listed();
      assert!(
         left.contains("old 904.") && left.contains("old 903."),
         "{left}"
      );
      assert!(!left.contains("old 902."), "{left}");

      app.setting("clearLogsOnRestart").switch(true);
      app.restart();
      assert!(!listed().contains("old "));
   }
);

scenario!(keeps_the_pictures_of_deleted_messages, |app| {
   if !uses_database() {
      return;
   }
   app.setting("keepAcrossRestarts").switch(true);
   app.setting("saveImages").switch(true);
   for (id, name) in [(900, "cat.png"), (901, "notes.txt")] {
      let _ = app.receive(Event::MessageCreate, &Message::new(id).file(name));
   }
   app.web("https://cdn.discordapp.com/", 200, &"picture");
   for id in [900, 901] {
      let _ = app.receive(Event::MessageDelete, &Message::new(id));
   }
   let fetched = app.fetched();
   assert!(
      fetched.iter().any(|url| url.contains("cat.png")),
      "{fetched:?}"
   );
   assert!(
      !fetched.iter().any(|url| url.contains("notes.txt")),
      "{fetched:?}"
   );
});

scenario!(an_ignored_webhook_is_not_logged_when_deleted, |app| {
   if !uses_database() {
      return;
   }
   app.setting("ignoreWebhooks").switch(true);
   let from_hook = Message::new(900).saying("from a hook").webhook(77);
   let _ = app.receive(Event::MessageCreate, &from_hook);
   let _ = app.receive(
      Event::MessageCreate,
      &Message::new(901).saying("from a user"),
   );
   // An edit can leave out who sent the message.
   let _ = app.receive(
      Event::MessageUpdate,
      &Message::new(900).saying("from a hook, edited"),
   );
   for id in [900, 901] {
      let _ = app.receive(Event::MessageDelete, &Message::new(id));
   }
   app.setting("openLogs").press();
   let listed = app.page().texts().join("\n");
   assert!(listed.contains("from a user"), "{listed}");
   assert!(!listed.contains("from a hook"), "{listed}");
});

scenario!(odd_dates_in_the_filter_find_nothing, |app| {
   if !uses_database() {
      return;
   }
   let _ = app.receive(Event::MessageCreate, &Message::new(900).saying("kept"));
   let _ = app.receive(Event::MessageDelete, &Message::new(900));
   app.setting("openLogs").press();
   for odd in [
      "before:9223372036854775807-1-1",
      "after:-9223372036854775808-1-1",
      "before:2026-99-99",
      "after:--",
   ] {
      app.page().type_text(0, odd);
      assert!(!app.page().texts().contains(&"kept"), "{odd}");
   }
   app.page().type_text(0, "");
   assert!(app.page().texts().contains(&"kept"));
});

scenario!(an_import_counts_a_repeated_message_once, |app| {
   const FILE: &str = r#"{"messages":[
      {"message_id":"1318000000000000001","channel_id":"5","status":"DELETED","message":{
         "id":"1318000000000000001","channel_id":"5","content":"gone","deleted":true,
         "timestamp":"2024-12-15T20:55:30.123Z","attachments":[],"embeds":[],
         "deletedTimestamp":"2024-12-15T15:56:00.000+9223372036854775807:00",
         "author":{"id":"7","username":"ann"}}},
      {"message_id":"1318000000000000001","channel_id":"5","status":"DELETED","message":{
         "id":"1318000000000000001","channel_id":"5","content":"gone","deleted":true,
         "timestamp":"2024-12-15T20:55:30.123Z","attachments":[],"embeds":[],
         "deletedTimestamp":"2024-12-15T15:56:00.000Z",
         "author":{"id":"7","username":"ann"}}}
   ]}"#;
   if !uses_database() {
      return;
   }
   let path = std::env::temp_dir().join(format!("sunbird-twice-{}.json", std::process::id()));
   std::fs::write(&path, FILE).unwrap();
   app.setting("daysToKeep").number(0.0);
   app.setting("keepAcrossRestarts").switch(true);
   app.pick_path(&path);
   app.setting("importLogs").press();
   std::fs::remove_file(&path).unwrap();
   let toasts = app.toasts();
   assert!(
      toasts
         .iter()
         .any(|toast| toast == "Successfully imported 1 logs" || toast == "Imported 1 of 2 logs"),
      "{toasts:?}"
   );
});

scenario!(the_cleanup_takes_old_server_messages_off_the_logs, |app| {
   let listed = || {
      app.setting("openLogs").press();
      app.page().texts().join("\n")
   };
   let server = app.server();
   app.setting("daysToKeep").number(0.0);
   app.setting("timeBasedCleanupMinutes").number(60.0);
   for (saved, id) in [(false, 900), (true, 910)] {
      app.setting("keepAcrossRestarts").switch(saved);
      let old = Message::new(id)
         .in_server(server)
         .in_channel(77)
         .saying("from a server");
      let dm = Message::new(id + 1).in_channel(78).saying("from a friend");
      for message in [&old, &dm] {
         let _ = app.receive(Event::MessageCreate, message);
         assert!(
            app.receive(Event::MessageDelete, message).is_none(),
            "{saved}"
         );
      }
      let listed = listed();
      assert!(listed.contains("from a friend"), "{saved}: {listed}");
      assert!(!listed.contains("from a server"), "{saved}: {listed}");
   }
});

scenario!(the_cleanup_spares_the_open_channel, |app| {
   let server = app.server();
   let channel = server.channel().open();
   app.setting("daysToKeep").number(0.0);
   app.setting("timeBasedCleanupMinutes").number(60.0);
   app.setting("keepAcrossRestarts").switch(true);
   let logged = |id: u64, channel: u64, text: &str| {
      let message = Message::new(id)
         .in_server(server)
         .in_channel(channel)
         .saying(text);
      let _ = app.receive(Event::MessageCreate, &message);
      let _ = app.receive(Event::MessageDelete, &message);
   };
   let listed = || {
      app.setting("openLogs").press();
      app.page().texts().join("\n")
   };
   logged(900, channel.id(), "in the open channel");
   logged(901, 77, "somewhere else");
   let before = listed();
   assert!(before.contains("in the open channel"), "{before}");
   assert!(!before.contains("somewhere else"), "{before}");

   // With another channel open, the next save cleans the first one.
   let other = server.channel().open();
   logged(902, other.id(), "in the other channel");
   let after = listed();
   assert!(after.contains("in the other channel"), "{after}");
   assert!(!after.contains("in the open channel"), "{after}");
   app.restart();
   let saved = listed();
   assert!(saved.contains("in the other channel"), "{saved}");
   assert!(!saved.contains("in the open channel"), "{saved}");
});
