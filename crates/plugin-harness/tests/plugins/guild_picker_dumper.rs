use std::{
   io::ErrorKind,
   time::Duration,
};

use phoenix_runtime::wasm::files::downloads;
use plugin_harness::{
   Api,
   App,
   Method,
   Server,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// How many emoji archives are where the plugin saves them.
fn archives() -> usize {
   let folder = downloads().expect("there is a downloads folder");
   match folder.read_dir() {
      Ok(files) => {
         files
            .map(|file| file.expect("the downloads folder can be read"))
            .filter(|file| file.file_name().to_string_lossy().contains("-emojis"))
            .count()
      },
      Err(err) if err.kind() == ErrorKind::NotFound => 0,
      Err(err) => panic!("the downloads folder can't be read: {err}"),
   }
}

/// Has Discord list `body` as the server's `what`.
fn lists(app: &App, server: Server, what: &str, body: &Value) {
   app.reply_with(
      Api::Other {
         method: Method::Get,
         path:   format!("/guilds/{}/{what}", server.id()),
      },
      200,
      body,
   );
}

scenario!(adds_both_rows_to_every_server, |app| {
   let server = app.server();
   let rows = app.server_actions();
   let labels = rows.iter().map(|row| row.label()).collect::<Vec<_>>();
   assert_eq!(labels, ["Download Emojis", "Download Stickers"]);
   assert!(rows.iter().all(|row| row.shown_on(server)));
});

// No download below is answered with a file, so none of them ends in a saved
// archive.

scenario!(asks_for_each_emoji_at_its_largest, |app| {
   let server = app.server();
   lists(
      app,
      server,
      "emojis",
      &json!([
         { "id": "11", "name": "still", "animated": false },
         { "id": "12", "name": "moving", "animated": true },
      ]),
   );
   app.server_actions()[0].press(server);
   let fetched = app.fetched();
   assert_eq!(
      fetched[0],
      "https://media.discordapp.net/emojis/11.png?size=512&quality=lossless"
   );
   assert_eq!(
      fetched[1],
      "https://media.discordapp.net/emojis/12.gif?size=512&quality=lossless"
   );
   assert!(app.toasts().is_empty());
});

scenario!(
   asks_for_an_animated_sticker_as_a_gif_when_its_png_is_missing,
   |app| {
      let server = app.server();
      lists(
         app,
         server,
         "stickers",
         &json!([{ "id": "21", "name": "wave", "format_type": 2 }]),
      );
      let png = "https://media.discordapp.net/stickers/21.png?size=4096&lossless=true";
      app.web_bytes(png, 404, b"");
      app.server_actions()[1].press(server);
      assert_eq!(app.fetched(), [
         png,
         "https://media.discordapp.net/stickers/21.gif?size=4096&lossless=true",
      ]);
   }
);

scenario!(
   a_server_discord_does_not_answer_for_downloads_nothing,
   |app| {
      let server = app.server();
      app.reply(
         Api::Other {
            method: Method::Get,
            path:   format!("/guilds/{}/emojis", server.id()),
         },
         404,
      );
      app.server_actions()[0].press(server);
      assert!(app.fetched().is_empty());
   }
);

scenario!(saves_no_archive_of_error_pages, |app| {
   let server = app.server();
   lists(
      app,
      server,
      "emojis",
      &json!([
         { "id": "11", "name": "still", "animated": false },
         { "id": "12", "name": "moving", "animated": true },
      ]),
   );
   let urls = [
      "https://media.discordapp.net/emojis/11.png?size=512&quality=lossless",
      "https://media.discordapp.net/emojis/12.gif?size=512&quality=lossless",
   ];
   app.web_bytes(urls[0], 404, b"gone");
   app.web_bytes(urls[1], 429, b"slow down");
   let before = archives();
   app.server_actions()[0].press(server);
   app.elapse(Duration::from_millis(200));
   assert_eq!(app.fetched(), urls, "each is asked for once");
   assert_eq!(archives(), before);
});
