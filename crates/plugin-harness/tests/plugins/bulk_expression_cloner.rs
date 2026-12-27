use std::{
   thread,
   time::Duration,
};

use plugin_harness::{
   Api,
   App,
   Method,
   Surface,
   scenario,
};
use serde_json::json;

// The boxes to press on the first step, top to bottom: the two tabs, the three
// kinds, the servers' icons, then the list from the server it starts at. Next
// to a typed search there is one more, which clears it.
const STICKERS: usize = 1;
const ANIMATED: usize = 4;
const RAIL: usize = 5;
/// The fold and Select all of the first server, with three servers in the rail.
const FOLD: usize = RAIL + 3;
const SELECT_ALL: usize = FOLD + 1;
const TILES: usize = FOLD + 2;

/// The first sticker: two tabs, three servers, the fold and Select all come
/// before it.
const STICKER_TILES: usize = 2 + 3 + 2;

const NOTHING: &str = "Nothing selected";
const RUNNING: &str = "You can close this window. Cloning continues in the background.";

fn read(path: &str) -> Api {
   Api::Other {
      method: Method::Get,
      path:   path.to_owned(),
   }
}

fn post(path: &str) -> Api {
   Api::Other {
      method: Method::Post,
      path:   path.to_owned(),
   }
}

fn servers(app: &App) {
   app.offers(Surface::Notices);
   app.reply_with(
      read("/users/@me/guilds?limit=200"),
      200,
      &json!([
         { "id": "7", "name": "Seven's Den", "icon": "abc", "owner": false, "permissions": "0" },
         { "id": "8", "name": "Eight", "icon": null, "owner": true, "permissions": "0" },
         { "id": "9", "name": "Nine", "icon": null, "owner": false, "permissions": "8796093022208" }
      ]),
   );
}

fn emojis() -> serde_json::Value {
   json!([
      { "id": "70", "name": "wave", "animated": false },
      { "id": "71", "name": "party", "animated": true },
      { "id": "72", "name": "Waves", "animated": false }
   ])
}

/// Opens the window on server 7, whose list starts there.
fn open(app: &App, child: &str) {
   servers(app);
   app.reply_with(read("/guilds/7/emojis"), 200, &emojis());
   app.reply_with(
      read("/guilds/7/stickers"),
      200,
      &json!([
         { "id": "80", "name": "hello", "format_type": 1 },
         { "id": "81", "name": "moving", "format_type": 3 }
      ]),
   );
   app.press_menu_row("guild", &json!({ "guild_id": "7" }), &["clone", child]);
}

fn shows(app: &App, words: &str) -> bool {
   app.page().texts().contains(&words)
}

#[track_caller]
fn assert_shows(app: &App, words: &str) {
   assert!(
      shows(app, words),
      "no {words:?} in {:?}",
      app.page().texts()
   );
}

/// Whether the page shows `words` one after the other.
#[track_caller]
fn assert_order(app: &App, words: &[&str]) {
   let page = app.page();
   let shown = page
      .texts()
      .into_iter()
      .filter(|text| words.contains(text))
      .collect::<Vec<_>>();
   assert_eq!(shown, words);
}

/// Server 8 as a destination that is asked for.
fn eight(app: &App, emojis: &serde_json::Value) {
   app.reply_with(
      read("/guilds/8"),
      200,
      &json!({ "id": "8", "name": "Eight", "icon": "xyz", "emojis": emojis }),
   );
}

fn picture(app: &App, id: &str, animated: bool) {
   app.web_bytes(
      &format!(
         "https://cdn.discordapp.com/emojis/{id}.webp?size=4096&lossless=true&animated={animated}"
      ),
      200,
      b"\x89PNG",
   );
}

/// How often the plugin asked for the account's servers.
fn server_reads(app: &App) -> usize {
   app.raw_requests()
      .iter()
      .filter(|request| request.url.ends_with("/users/@me/guilds?limit=200"))
      .count()
}

/// Presses the last button called `label`.
#[track_caller]
fn press(app: &App, label: &str) {
   let page = app.page();
   let at = page
      .buttons()
      .iter()
      .rposition(|button| *button == label)
      .unwrap_or_else(|| panic!("no {label:?} in {:?}", page.buttons()));
   page.press(at);
}

fn tiles(app: &App) -> Vec<String> {
   app.page()
      .images()
      .into_iter()
      .filter(|url| url.contains("/emojis/") && url.contains("size=48"))
      .map(str::to_owned)
      .collect()
}

scenario!(
   the_server_menu_opens_the_picker_on_that_server,
   offers = Surface::Menus,
   |app| {
      open(app, "pick");
      let page = app.page();
      for words in [
         "Clone Expressions",
         "Pick the emojis and stickers you want to copy.",
         "Emoji",
         "Stickers",
         "All",
         "Static",
         "Animated",
         "SEVEN'S DEN",
         "3",
         "Select all",
         "EIGHT",
         "Emojis for this server haven't been loaded yet.",
         "Load",
         NOTHING,
      ] {
         assert_shows(app, words);
      }
      assert_eq!(page.buttons(), [
         "Select shown",
         "Clear",
         "Cancel",
         "Next (0)"
      ]);
      assert!(page.focuses());
      assert_eq!(tiles(app).len(), 3);
      assert!(
         page
            .images()
            .contains(&"https://cdn.discordapp.com/icons/7/abc.webp?size=64")
      );
   }
);

scenario!(
   the_menu_has_the_originals_rows,
   offers = Surface::Menus,
   |app| {
      let rows = app.menu_rows("guild", &json!({ "guild_id": "7" }));
      assert_eq!(rows[0]["label"], "Clone Expressions");
      let labels = rows[0]["children"]
         .as_array()
         .unwrap()
         .iter()
         .map(|child| child["label"].as_str().unwrap())
         .collect::<Vec<_>>();
      assert_eq!(labels, ["Pick Emojis & Stickers…", "Clone Everything…"]);
   }
);

scenario!(
   another_server_is_picked_and_loaded,
   offers = Surface::Menus,
   |app| {
      open(app, "pick");
      app.page().press_box(RAIL + 1);
      // The list goes round, so the servers above it are still there.
      assert_order(app, &["EIGHT", "NINE", "SEVEN'S DEN"]);
      assert_eq!(tiles(app).len(), 3);
      app.reply_with(
         read("/guilds/8/emojis"),
         200,
         &json!([{ "id": "90", "name": "cat", "animated": false }]),
      );
      app.page().press_box(FOLD + 1);
      assert_eq!(tiles(app).len(), 4);

      app.page().press_box(TILES);
      assert_shows(app, ":cat:");
      assert_shows(app, "from Eight");
      app.page().press_box(RAIL);
      assert_order(app, &["SEVEN'S DEN", "EIGHT", "NINE"]);
      assert_shows(app, "1 static selected");
   }
);

scenario!(
   a_failed_load_can_be_tried_again,
   offers = Surface::Menus,
   |app| {
      open(app, "pick");
      app.page().press_box(RAIL + 1);
      app.reply_with(read("/guilds/8/emojis"), 500, &json!({}));
      app.page().press_box(FOLD + 1);
      assert_shows(app, "Load");
      assert!(
         app.notices()
            .iter()
            .any(|notice| { notice.args["text"] == "Couldn't load that server's emojis" })
      );
   }
);

scenario!(
   search_and_kinds_narrow_the_list,
   offers = Surface::Menus,
   |app| {
      open(app, "pick");
      app.page().type_text(0, " WAVE ");
      assert_eq!(tiles(app).len(), 2);
      assert!(!shows(app, "EIGHT"));
      press(app, "Select shown");
      assert_shows(app, "2 static selected");
      app.page().type_text(0, "nope");
      assert_shows(app, "No emojis match \"nope\"");
      assert!(tiles(app).is_empty());
      // The box to clear it comes after the tabs.
      app.page().press_box(2);
      assert_eq!(tiles(app).len(), 3);
      app.page().press_box(ANIMATED);
      assert_eq!(tiles(app).len(), 1);
      assert_shows(app, "2 static selected");
   }
);

scenario!(ticking_and_unticking, offers = Surface::Menus, |app| {
   open(app, "pick");
   app.page().press_box(TILES);
   for words in [":wave:", "from Seven's Den", "1/3", "1 static selected"] {
      assert_shows(app, words);
   }
   assert!(app.page().buttons().contains(&"Next (1)"));
   assert_eq!(app.page().picked_images().len(), 1);
   app.page().press_box(TILES);
   assert_shows(app, NOTHING);
   assert!(app.page().picked_images().is_empty());

   app.page().press_box(SELECT_ALL);
   for words in ["3/3", "Deselect all", "2 static, 1 animated selected"] {
      assert_shows(app, words);
   }
   assert_eq!(app.page().buttons()[0], "Deselect shown");
   app.page().press_box(SELECT_ALL);
   assert_shows(app, NOTHING);

   press(app, "Select shown");
   assert!(app.page().buttons().contains(&"Next (3)"));
   press(app, "Clear");
   assert_shows(app, NOTHING);
   // Nothing to go on with.
   press(app, "Next (0)");
   assert_shows(app, "Pick the emojis and stickers you want to copy.");
});

scenario!(a_server_folds, offers = Surface::Menus, |app| {
   open(app, "pick");
   app.page().press_box(FOLD);
   assert!(tiles(app).is_empty());
   assert_shows(app, "SEVEN'S DEN");
   app.page().press_box(FOLD);
   assert_eq!(tiles(app).len(), 3);
});

scenario!(
   only_stickers_that_are_no_picture_are_not_ticked,
   offers = Surface::Menus,
   |app| {
      open(app, "pick");
      app.page().press_box(STICKERS);
      assert!(!shows(app, "All"));
      assert_shows(app, "moving");
      assert_shows(app, "Stickers for this server haven't been loaded yet.");
      app.page().press_box(STICKER_TILES + 1);
      assert_shows(app, "Lottie stickers can't be uploaded by users");
      assert_shows(app, NOTHING);
      app.page().press_box(STICKER_TILES);
      for words in ["hello", "from Seven's Den", "1/1", "1 sticker selected"] {
         assert_shows(app, words);
      }
      assert_eq!(app.page().picked_images().len(), 1);
      app.page().press_box(STICKER_TILES);
      assert_shows(app, NOTHING);
   }
);

scenario!(
   the_destination_step_and_back,
   offers = Surface::Menus,
   |app| {
      open(app, "pick");
      press(app, "Select shown");
      press(app, "Next (3)");
      for words in [
         "Choose where they should go.",
         "Create a new server",
         "Fresh server with 50 static, 50 animated and 5 sticker slots",
         "Eight",
         "Nine",
         "3 items: 2 static, 1 animated",
         "Skip duplicates",
         "Create servers when full",
         "Make extra servers (up to 5) once the destination runs out of slots.",
         "Name for extra servers",
         "Pick a destination.",
      ] {
         assert_shows(app, words);
      }
      // No permission there.
      assert!(!shows(app, "Seven's Den"));
      assert_eq!(app.page().buttons(), ["Back", "Start Cloning"]);

      app.page().press_box(0);
      assert_shows(
         app,
         "New server has room for 50 static, 50 animated, 5 stickers.",
      );
      assert_eq!(app.page().reopened_inputs(), [
         "",
         "Expression Vault",
         "Expression Vault"
      ]);

      app.reply_with(
         read("/guilds/8"),
         200,
         &json!({
            "id": "8",
            "name": "Eight",
            "premium_tier": 0,
            "features": [],
            "stickers": [],
            "emojis": (0..49)
               .map(|id| json!({ "id": (100 + id).to_string(), "name": "x", "animated": false }))
               .collect::<Vec<_>>()
         }),
      );
      app.page().press_box(1);
      for words in [
         "Static 49/50",
         "Animated 0/50",
         "Stickers 0/5",
         "Eight has room for 1 static, 50 animated, 5 stickers.",
         "Will create 1 extra server for the overflow.",
      ] {
         assert_shows(app, words);
      }
      // Without extra servers one of them has no place.
      app.page().press_box(4);
      assert_shows(
         app,
         "1 item won't fit and will be skipped. Turn on \"Create servers when full\" to fit \
          everything.",
      );
      app.page().type_text(0, "nin");
      assert!(!shows(app, "Eight"));
      app.page().type_text(0, "zzz");
      assert_shows(app, "No matching servers you can add expressions to");

      press(app, "Back");
      assert_shows(app, "2 static, 1 animated selected");
      assert!(app.page().buttons().contains(&"Next (3)"));
   }
);

scenario!(
   everything_goes_straight_to_the_destination,
   offers = Surface::Menus,
   |app| {
      open(app, "all");
      // The sticker that is no picture stays behind.
      assert_shows(app, "4 items: 2 static, 1 animated, 1 sticker");
      assert!(app.notices().is_empty());
   }
);

scenario!(
   a_message_brings_its_emojis,
   offers = Surface::Menus,
   |app| {
      servers(app);
      let message = json!({ "message": {
         "content": "<:wave:70> https://cdn.discordapp.com/emojis/75.webp?size=48&animated=true&name=spin"
      } });
      app.press_menu_row("message", &message, &["bulk", "clone"]);
      assert_shows(app, "2 items: 1 static, 1 animated");
      servers(app);
      app.press_menu_row("message", &message, &["bulk", "more"]);
      assert_shows(app, "OTHER SERVERS");
      assert_shows(app, "2/2");
      assert_eq!(tiles(app).len(), 2);
   }
);

scenario!(a_clone_runs_to_its_end, offers = Surface::Menus, |app| {
   let png = b"\x89PNG\r\n\x1a\n";
   open(app, "pick");
   app.page().press_box(TILES);
   press(app, "Next (1)");
   app.reply_with(
      read("/guilds/8"),
      200,
      &json!({ "id": "8", "name": "Eight", "emojis": [] }),
   );
   app.page().press_box(1);
   app.reply_with(
      read("/guilds/8"),
      200,
      &json!({ "id": "8", "name": "Eight", "emojis": [] }),
   );
   app.web_bytes(
      "https://cdn.discordapp.com/emojis/70.webp?size=4096&lossless=true&animated=false",
      200,
      png,
   );
   app.reply_with(post("/guilds/8/emojis"), 201, &json!({ "id": "99" }));
   press(app, "Start Cloning");
   for words in [
      "Done.",
      "1 cloned",
      "0 skipped",
      "0 failed",
      "0 remaining",
      "Eight",
      "CLONED",
      "wave",
      "Cloned to Eight",
   ] {
      assert_shows(app, words);
   }
   assert!(!shows(app, RUNNING));
   let sent = app
      .raw_requests()
      .into_iter()
      .find(|request| request.url.ends_with("/guilds/8/emojis") && request.method == "POST")
      .expect("the emoji was uploaded");
   let body = serde_json::from_slice::<serde_json::Value>(&sent.body).unwrap();
   assert_eq!(body["name"], "wave");
   assert_eq!(body["image"], "data:image/png;base64,iVBORw0KGgo=");
   assert!(app.notices().iter().any(|notice| {
      notice.args["text"] == "Expression clone finished: 1/1 cloned"
         && notice.args["kind"] == "success"
   }));

   let rows = app.menu_rows("guild", &json!({ "guild_id": "7" }));
   assert_eq!(rows[0]["children"][2]["label"], "View Last Clone");
   servers(app);
   press(app, "Clone More");
   assert_shows(app, NOTHING);
});

/// The server a sticker goes to, which has room for `free` of them.
fn sticker_target(app: &App, free: usize) {
   let kept = (free..5)
      .map(|id| json!({ "id": (200 + id).to_string(), "name": format!("kept {id}") }))
      .collect::<Vec<_>>();
   app.reply_with(
      read("/guilds/8"),
      200,
      &json!({ "id": "8", "name": "Eight", "emojis": [], "stickers": kept }),
   );
}

scenario!(a_sticker_goes_out_as_a_file, offers = Surface::Menus, |app| {
   servers(app);
   app.reply_with(read("/guilds/7/emojis"), 200, &json!([]));
   app.reply_with(
      read("/guilds/7/stickers"),
      200,
      &json!([
         { "id": "80", "name": " Hi there ", "format_type": 1, "description": "a cat", "tags": "cat" },
         { "id": "82", "name": "x", "format_type": 4, "description": "y", "tags": "" }
      ]),
   );
   app.press_menu_row("guild", &json!({ "guild_id": "7" }), &["clone", "all"]);
   assert_shows(app, "2 items: 2 stickers");
   sticker_target(app, 1);
   app.page().press_box(1);
   assert_shows(app, "Stickers 4/5");
   for (id, ext, size) in [("80", "png", 4096), ("82", "gif", 2048)] {
      app.web_bytes(
         &format!(
            "https://media.discordapp.net/stickers/{id}.{ext}?size={size}&lossless=true&animated=true"
         ),
         200,
         b"\x89PNG\0\xff",
      );
   }
   // Too large to upload.
   app.web_bytes(
      "https://media.discordapp.net/stickers/82.gif?size=4096&lossless=true&animated=true",
      200,
      &vec![0; 512 * 1024 + 1],
   );
   app.reply_with(post("/guilds"), 201, &json!({ "id": "50", "name": "Expression Vault" }));
   for guild in [8, 50] {
      app.reply_with(post(&format!("/guilds/{guild}/stickers")), 201, &json!({ "id": "99" }));
   }
   press(app, "Start Cloning");
   app.wait_until("the clone ends", |app| shows(app, "Done."));
   for words in [
      "Done.",
      "2 cloned",
      "0 failed",
      "Cloned to Eight",
      "Cloned to Expression Vault",
   ] {
      assert_shows(app, words);
   }
   let sent = |guild: u64| {
      let path = format!("/guilds/{guild}/stickers");
      let sent = app
         .raw_requests()
         .into_iter()
         .find(|request| request.url.ends_with(&path) && request.method == "POST")
         .expect("the sticker was uploaded");
      assert!(sent.headers.iter().any(|(name, value)| {
         name == "Content-Type" && value.starts_with("multipart/form-data; boundary=")
      }));
      sent.body
   };
   let holds = |body: &[u8], part: &[u8]| body.windows(part.len()).any(|found| found == part);
   let first = sent(8);
   for part in [
      &b"name=\"name\"\r\n\r\nHi there\r\n"[..],
      b"name=\"description\"\r\n\r\na cat\r\n",
      b"name=\"tags\"\r\n\r\ncat\r\n",
      b"Content-Type: image/png\r\n\r\n\x89PNG\0\xff\r\n",
   ] {
      assert!(holds(&first, part), "{:?}", String::from_utf8_lossy(&first));
   }
   let second = sent(50);
   for part in [
      &b"name=\"name\"\r\n\r\nx_\r\n"[..],
      b"name=\"description\"\r\n\r\n\r\n",
      b"name=\"tags\"\r\n\r\nx_\r\n",
      b"Content-Type: image/gif",
   ] {
      assert!(holds(&second, part), "{:?}", String::from_utf8_lossy(&second));
   }
});

scenario!(
   a_message_brings_its_sticker,
   offers = Surface::Menus,
   |app| {
      let message = |format: u8| {
         json!({ "message": {
            "content": "",
            "sticker_items": [{ "id": "85", "name": "hey", "format_type": format }]
         } })
      };
      assert!(app.menu_rows("message", &message(3)).is_empty());
      let rows = app.menu_rows("message", &message(1));
      assert_eq!(rows[0]["children"][0]["label"], "Clone Sticker\u{2026}");
      assert_eq!(rows[0]["children"][1]["label"], "Pick more expressions\u{2026}");

      servers(app);
      app.reply_with(read("/stickers/85"), 404, &json!({ "message": "Unknown Sticker", "code": 10060 }));
      app.press_menu_row("message", &message(1), &["bulk", "sticker"]);
      assert!(app.notices().iter().any(|notice| {
         notice.args["text"] == "Couldn't load that sticker"
      }));

      app.reply_with(
         read("/stickers/85"),
         200,
         &json!({ "id": "85", "name": "hey", "format_type": 1, "description": "", "tags": "wave", "guild_id": "8" }),
      );
      app.press_menu_row("message", &message(1), &["bulk", "sticker"]);
      assert_shows(app, "1 item: 1 sticker");
      servers(app);
      app.press_menu_row("message", &message(1), &["bulk", "more"]);
      assert_shows(app, "1 sticker selected");
      assert!(app.page().images().iter().any(|url| url.contains("/stickers/85.png")));
   }
);

scenario!(
   a_name_the_destination_has_is_skipped,
   offers = Surface::Menus,
   |app| {
      open(app, "pick");
      app.page().press_box(TILES);
      press(app, "Next (1)");
      let full = json!({
         "id": "8",
         "name": "Eight",
         "emojis": [{ "id": "5", "name": "WAVE", "animated": false }]
      });
      app.reply_with(read("/guilds/8"), 200, &full);
      app.page().press_box(1);
      app.reply_with(read("/guilds/8"), 200, &full);
      press(app, "Start Cloning");
      assert_shows(app, "1 skipped");
      assert_shows(app, "\"wave\" already exists in Eight");
      assert!(app.fetched().is_empty());
   }
);

scenario!(
   a_running_clone_can_be_hidden_and_cancelled,
   offers = Surface::Menus,
   |app| {
      let made = json!({ "id": "50", "name": "Expression Vault" });
      open(app, "pick");
      press(app, "Select shown");
      press(app, "Next (3)");
      app.page().press_box(0);
      app.reply_with(post("/guilds"), 201, &made);
      for id in ["70", "72"] {
         app.web_bytes(
            &format!(
               "https://cdn.discordapp.com/emojis/{id}.webp?size=4096&lossless=true&animated=false"
            ),
            200,
            b"\x89PNG",
         );
      }
      app.reply_with(post("/guilds/50/emojis"), 201, &json!({}));
      press(app, "Start Cloning");
      // It waits between two uploads.
      for words in [
         RUNNING,
         "NEW",
         "Created server \"Expression Vault\"",
         "Cloning\u{2026} 1 / 3",
      ] {
         assert_shows(app, words);
      }
      assert_eq!(app.page().buttons(), ["Hide", "Cancel Clone"]);
      let rows = app.menu_rows("guild", &json!({ "guild_id": "7" }));
      let labels = rows[0]["children"]
         .as_array()
         .unwrap()
         .iter()
         .skip(2)
         .map(|child| child["label"].as_str().unwrap())
         .collect::<Vec<_>>();
      assert_eq!(labels, ["View Clone Progress", "Cancel Running Clone"]);

      press(app, "Hide");
      app.press_menu_row("guild", &json!({ "guild_id": "7" }), &["clone", "progress"]);
      assert_shows(app, RUNNING);
      press(app, "Cancel Clone");
      app.wait_until("the clone stops", |app| shows(app, "Cancelled"));
      assert_eq!(app.page().buttons(), ["Clone More", "Close"]);
      assert_shows(app, "1 cloned");
   }
);

scenario!(a_rate_limit_is_waited_out, offers = Surface::Menus, |app| {
   open(app, "pick");
   app.page().press_box(TILES);
   press(app, "Next (1)");
   app.page().press_box(0);
   app.reply_with(post("/guilds"), 429, &json!({ "retry_after": 1.0 }));
   press(app, "Start Cloning");
   assert!(
      app.page()
         .texts()
         .iter()
         .any(|text| text.starts_with("Rate limited by Discord. Resuming in"))
   );
   app.reply_with(
      post("/guilds"),
      400,
      &json!({ "code": 30001, "message": "Maximum number of guilds reached (100)" }),
   );
   app.wait_until("the clone stops", |app| {
      shows(app, "Stopped: Maximum number of guilds reached (100)")
   });
   assert_eq!(app.page().buttons(), ["Clone More", "Close"]);
});

/// Fifty static emojis, all the slots a server has.
fn full() -> serde_json::Value {
   (0..50)
      .map(|id| json!({ "id": (100 + id).to_string(), "name": "x", "animated": false }))
      .collect()
}

/// Goes on to server 8, which holds `held`, with the three emojis of server 7:
/// two static ones, then an animated one.
fn three_to_eight(app: &App, held: &serde_json::Value) {
   open(app, "pick");
   eight(app, held);
   press(app, "Select shown");
   press(app, "Next (3)");
   app.page().press_box(1);
   for (id, animated) in [("70", false), ("72", false), ("71", true)] {
      picture(app, id, animated);
   }
}

/// How often the plugin sent something to `path`.
fn posts(app: &App, path: &str) -> usize {
   app.raw_requests()
      .iter()
      .filter(|request| request.url.ends_with(path) && request.method == "POST")
      .count()
}

scenario!(
   a_refused_extra_server_skips_what_does_not_fit,
   offers = Surface::Menus,
   |app| {
      app.setting("uploadDelay").number(0.0);
      three_to_eight(app, &full());
      app.reply_with(
         post("/guilds"),
         400,
         &json!({ "code": 30001, "message": "Maximum number of guilds reached (100)" }),
      );
      app.reply_with(post("/guilds/8/emojis"), 201, &json!({}));
      press(app, "Start Cloning");
      for words in [
         "Done.",
         "No more extra servers: Maximum number of guilds reached (100)",
         "No free static slots left",
         "2 skipped",
         "1 cloned",
         "0 remaining",
      ] {
         assert_shows(app, words);
      }
      assert_eq!(posts(app, "/guilds"), 1);
   }
);

scenario!(
   an_extra_server_discord_did_not_confirm_is_not_asked_for_twice,
   offers = Surface::Menus,
   |app| {
      app.setting("uploadDelay").number(0.0);
      three_to_eight(app, &full());
      app.reply_with(post("/guilds"), 500, &json!({ "message": "It broke" }));
      app.reply_with(post("/guilds/8/emojis"), 201, &json!({}));
      press(app, "Start Cloning");
      app.wait_until("the clone ends", |app| shows(app, "Done."));
      assert_shows(
         app,
         "No more extra servers: Discord didn't confirm the new server. Check your server list before \
          trying again",
      );
      assert_shows(app, "2 skipped");
      assert_shows(app, "1 cloned");
      assert_eq!(posts(app, "/guilds"), 1);
   }
);

scenario!(
   a_captcha_on_an_upload_ends_the_clone,
   offers = Surface::Menus,
   |app| {
      app.setting("uploadDelay").number(0.0);
      three_to_eight(app, &json!([]));
      app.reply_with(
         post("/guilds/8/emojis"),
         400,
         &json!({ "captcha_key": ["required"] }),
      );
      press(app, "Start Cloning");
      assert!(app.notices().iter().any(|notice| {
         notice.args["text"]
            == "Expression clone stopped: Discord asked for a captcha. Do this step manually in \
                the client, then retry"
      }));
      assert_eq!(posts(app, "/guilds/8/emojis"), 1);
   }
);

scenario!(
   a_destination_that_shuts_us_out_ends_the_clone,
   offers = Surface::Menus,
   |app| {
      app.setting("uploadDelay").number(0.0);
      three_to_eight(app, &json!([]));
      app.reply_with(
         post("/guilds/8/emojis"),
         403,
         &json!({ "code": 50013, "message": "Missing Permissions" }),
      );
      press(app, "Start Cloning");
      assert_shows(app, "Stopped: You can't add expressions to Eight anymore");
      assert_eq!(posts(app, "/guilds"), 0);
      assert_eq!(posts(app, "/guilds/8/emojis"), 1);
   }
);

scenario!(
   only_an_upload_is_waited_after,
   offers = Surface::Menus,
   |app| {
      app.setting("uploadDelay").number(5000.0);
      // One is a duplicate, and the other has no slot left.
      let mut held = full();
      held[0]["name"] = json!("wave");
      open(app, "pick");
      eight(app, &held);
      app.page().press_box(TILES);
      app.page().press_box(TILES + 2);
      press(app, "Next (2)");
      app.page().press_box(1);
      picture(app, "72", false);
      app.reply_with(post("/guilds"), 403, &json!({ "message": "No" }));
      press(app, "Start Cloning");
      assert_shows(app, "Done.");
      assert_shows(app, "2 skipped");
   }
);

scenario!(
   nothing_is_sent_as_another_account,
   offers = Surface::Menus,
   |app| {
      app.setting("uploadDelay").number(0.0);
      three_to_eight(app, &json!([]));
      app.reply_with(post("/guilds/8/emojis"), 201, &json!({}));
      // The client has the other account before it tells the plugin.
      app.switch_on_fetch(42);
      press(app, "Start Cloning");
      assert_shows(app, "Cancelled");
      assert_eq!(posts(app, "/guilds/8/emojis"), 0);
   }
);

scenario!(
   cancelling_during_the_last_upload_is_cancelled,
   offers = Surface::Menus,
   |app| {
      open(app, "pick");
      eight(app, &json!([]));
      app.page().press_box(TILES);
      app.page().press_box(TILES + 2);
      press(app, "Next (2)");
      app.page().press_box(1);
      picture(app, "70", false);
      picture(app, "72", false);
      app.reply_with(post("/guilds/8/emojis"), 201, &json!({}));
      press(app, "Start Cloning");
      assert_shows(app, "1 cloned");
      // The next request is the last upload, and switching accounts cancels.
      app.before_reply(|| {
         phoenix_runtime::wasm::host()
            .expect("the host runs")
            .account_switched(42);
         thread::sleep(Duration::from_millis(300));
      });
      app.wait_until("the clone stops", |app| shows(app, "Cancelled"));
      assert_shows(app, "2 cloned");
      assert!(
         app.notices()
            .iter()
            .any(|notice| notice.args["text"] == "Expression clone cancelled: 2/2 cloned")
      );
   }
);

scenario!(
   the_last_clone_keeps_its_icons_and_goes_on_once,
   offers = Surface::Menus,
   |app| {
      app.setting("uploadDelay").number(0.0);
      open(app, "pick");
      let full = (0..50)
         .map(|id| json!({ "id": (100 + id).to_string(), "name": "x", "animated": false }))
         .collect::<Vec<_>>();
      eight(app, &json!(full));
      app.page().press_box(TILES);
      press(app, "Next (1)");
      app.page().press_box(1);
      picture(app, "70", false);
      app.reply_with(
         post("/guilds"),
         201,
         &json!({ "id": "50", "name": "Expression Vault" }),
      );
      app.reply_with(post("/guilds/50/emojis"), 201, &json!({}));
      press(app, "Start Cloning");
      press(app, "Close");
      app.press_menu_row("guild", &json!({ "guild_id": "7" }), &["clone", "progress"]);
      assert!(
         app.page()
            .images()
            .contains(&"https://cdn.discordapp.com/icons/8/xyz.webp?size=64")
      );
      // The made server has no icon, so its letters stand in.
      assert_shows(app, "EV");

      // This window has no servers yet, so it asks for them.
      let reads = server_reads(app);
      app.reply_with(read("/users/@me/guilds?limit=200"), 500, &json!({}));
      press(app, "Clone More");
      assert_eq!(server_reads(app), reads + 1);
      assert_shows(app, "Done.");
      servers(app);
      press(app, "Clone More");
      assert_shows(app, NOTHING);
   }
);

scenario!(
   clone_more_starts_over_at_once,
   offers = Surface::Menus,
   |app| {
      open(app, "pick");
      eight(app, &json!([]));
      app.page().press_box(TILES);
      press(app, "Next (1)");
      app.page().press_box(1);
      app.reply_with(post("/guilds/8/emojis"), 201, &json!({}));
      picture(app, "70", false);
      press(app, "Start Cloning");
      let reads = server_reads(app);
      press(app, "Clone More");
      assert_eq!(server_reads(app), reads);
      assert_shows(app, NOTHING);
      assert_eq!(tiles(app).len(), 3);

      // The destination holds one more by now.
      eight(
         app,
         &json!([{ "id": "99", "name": "wave", "animated": false }]),
      );
      app.page().press_box(TILES);
      press(app, "Next (1)");
      assert_shows(app, "Static 1/50");
      assert_shows(app, "Pick a destination.");
   }
);

scenario!(
   a_server_without_stickers_gives_its_place_to_the_next,
   offers = Surface::Menus,
   |app| {
      open(app, "pick");
      app.page().press_box(STICKERS);
      // Two tabs and three servers, the second of which is picked.
      app.page().press_box(2 + 1);
      assert_order(app, &["EIGHT", "NINE", "SEVEN'S DEN"]);
      app.reply_with(read("/guilds/8/stickers"), 200, &json!([]));
      app.page().press_box(2 + 3 + 1);
      assert_order(app, &["NINE", "SEVEN'S DEN"]);
      assert!(!shows(app, "EIGHT"));
   }
);

scenario!(
   a_long_list_folds_what_it_does_not_draw,
   offers = Surface::Menus,
   |app| {
      servers(app);
      let many = |from: u32, count: u32| {
         (from..from + count)
            .map(|id| json!({ "id": id.to_string(), "name": "x", "animated": false }))
            .collect::<Vec<_>>()
      };
      app.reply_with(read("/guilds/7/emojis"), 200, &many(1000, 295));
      app.reply_with(read("/guilds/8/emojis"), 200, &many(2000, 10));
      app.press_menu_row("guild", &json!({ "guild_id": "7" }), &["clone", "pick"]);
      assert_eq!(tiles(app).len(), 295);
      // The load of the second server, after its fold.
      app.page().press_box(TILES + 295 + 1);
      assert_eq!(tiles(app).len(), 295);
      assert_order(app, &["SEVEN'S DEN", "EIGHT", "NINE"]);
      assert_shows(app, "10");

      // Its Select all works while it is folded, and a press opens it there.
      app.page().press_box(TILES + 295 + 1);
      assert_shows(app, "10 static selected");
      assert_shows(app, "10/10");
      app.page().press_box(TILES + 295);
      assert_eq!(tiles(app).len(), 305);
      assert_order(app, &["SEVEN'S DEN", "EIGHT", "NINE"]);
      app.page().press_box(TILES + 295);
      assert_eq!(tiles(app).len(), 295);
   }
);

scenario!(
   the_destinations_show_their_slots,
   offers = Surface::Menus,
   |app| {
      open(app, "pick");
      eight(app, &json!([]));
      app.reply_with(read("/guilds/9"), 403, &json!({ "message": "No" }));
      app.page().press_box(TILES);
      press(app, "Next (1)");
      assert_shows(app, "Static 0/50");
      assert_shows(app, "Pick a destination.");

      app.page().press_box(2);
      assert_shows(app, "Couldn't load that server's slots");
      assert!(!shows(app, "Loading\u{2026}"));
      app.reply_with(
         read("/guilds/9"),
         200,
         &json!({ "id": "9", "name": "Nine", "emojis": [], "premium_tier": 1 }),
      );
      app.page().press_box(2);
      assert_shows(
         app,
         "Nine has room for 100 static, 100 animated, 15 stickers.",
      );
      assert_shows(app, "Static 0/100");
   }
);

scenario!(
   the_glass_setting_changes_an_open_window,
   offers = Surface::Menus,
   |app| {
      app.setting("glassMode").pick("off");
      open(app, "pick");
      app.page().type_text(0, "party");
      assert!(!app.page().backgrounds().contains(&"#00000038"));
      app.setting("glassMode").pick("on");
      assert!(app.page().backgrounds().contains(&"#00000038"));
      assert_eq!(tiles(app).len(), 1);
      assert_eq!(app.page().reopened_inputs(), ["party"]);
      app.setting("glassMode").pick("off");
      assert!(!app.page().backgrounds().contains(&"#00000038"));
   }
);

scenario!(names_stop_at_their_limits, offers = Surface::Menus, |app| {
   open(app, "pick");
   app.page().press_box(TILES);
   press(app, "Next (1)");
   app.page().press_box(0);
   let full = "a".repeat(100);
   app.page().type_text(1, &format!("{full}bc"));
   assert_eq!(app.page().reopened_inputs()[1], full);
   // A full box takes nothing more, wherever it is put.
   app.page().type_text(1, &format!("b{full}"));
   assert_eq!(app.page().reopened_inputs()[1], full);
   app.page().type_text(2, &"b".repeat(96));
   assert_eq!(app.page().reopened_inputs()[2], "b".repeat(95));
});

scenario!(
   the_message_menu_names_a_known_server,
   offers = Surface::Menus,
   |app| {
      let labels = |content: &str| {
         app.menu_rows("message", &json!({ "message": { "content": content } }))
            .first()
            .map(|row| {
               [
                  row["label"].clone(),
                  row["children"][0]["label"].clone(),
                  row["children"][1]["label"].clone(),
               ]
            })
      };
      assert_eq!(labels("no emoji"), None);
      assert_eq!(labels("<:wave:70>").unwrap(), [
         "Bulk Clone",
         "Clone Emoji…",
         "Pick more expressions…"
      ]);
      open(app, "pick");
      assert_eq!(
         labels("<:wave:70>").unwrap()[2],
         "Pick more from Seven's Den…"
      );
      assert_eq!(labels("<:other:76>").unwrap()[2], "Pick more expressions…");
   }
);

scenario!(
   lists_what_the_client_keeps_without_asking,
   offers = Surface::Menus,
   |app| {
      app.offers(Surface::Notices);
      let server = app.server();
      let id = server.id();
      app.keeps_expressions(
         id,
         &emojis(),
         &json!([{ "id": "80", "name": "hello", "format_type": 1 }]),
      );
      app.reply_with(
         read("/users/@me/guilds?limit=200"),
         200,
         &json!([{ "id": id.to_string(), "name": "Kept", "icon": null, "owner": true, "permissions": "0" }]),
      );
      app.press_menu_row("guild", &json!({ "guild_id": id.to_string() }), &[
         "clone", "pick",
      ]);
      assert_shows(app, "KEPT");
      app.page().press_box(STICKERS);
      assert!(!shows(app, "Stickers for this server haven't been loaded yet."));
      app.page().press_box(0);
      assert!(!shows(app, "None of your servers have emojis"));
      assert_eq!(tiles(app).len(), 3);
      assert!(
         !app
            .requests()
            .iter()
            .any(|request| format!("{request:?}").contains("/emojis"))
      );
   }
);
