use plugin_harness::{
   Api,
   App,
   Channel,
   Message,
   Method,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const CSS: &str =
   "https://fonts.googleapis.com/css2?display=swap&family=M+PLUS+Rounded+1c:wght@300";
const FONT: &str = "https://fonts.gstatic.com/s/rounded.ttf";
const UPLOAD: &str = "https://storage.example/upload/quote";
/// One gray pixel.
const PIXEL: [u8; 67] = [
   0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
   0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x3A, 0x7E, 0x9B,
   0x55, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x68, 0x00, 0x00, 0x00,
   0x82, 0x00, 0x81, 0x77, 0xCD, 0x72, 0xB6, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
   0x42, 0x60, 0x82,
];

/// A font whose one glyph is half as wide as it is high and shows nothing.
fn font() -> Vec<u8> {
   let mut head = [0u8; 54];
   head[18..20].copy_from_slice(&1000u16.to_be_bytes());
   let mut hhea = [0u8; 36];
   hhea[34..36].copy_from_slice(&1u16.to_be_bytes());
   let tables: [(&[u8; 4], &[u8]); 4] = [
      (b"head", &head),
      (b"hhea", &hhea),
      (b"hmtx", &[0x01, 0xF4, 0, 0]),
      (b"maxp", &[0, 0, 0x50, 0, 0, 1]),
   ];
   let mut file = vec![0, 1, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0];
   let mut data = Vec::new();
   for (name, table) in tables {
      let at = 12 + tables.len() * 16 + data.len();
      file.extend_from_slice(name);
      file.extend_from_slice(&[0; 4]);
      file.extend_from_slice(&u32::try_from(at).unwrap().to_be_bytes());
      file.extend_from_slice(&u32::try_from(table.len()).unwrap().to_be_bytes());
      data.extend_from_slice(table);
   }
   file.extend(data);
   file
}

fn avatar(app: &App) -> String {
   let pick = ((app.me() + 1) >> 22) % 6;
   format!("https://cdn.discordapp.com/embed/avatars/{pick}.png")
}

fn online(app: &App) {
   app.web_bytes(
      CSS,
      200,
      format!("@font-face {{ src: url({FONT}) format('truetype'); }}").as_bytes(),
   );
   app.web_bytes(FONT, 200, &font());
   app.web_bytes(&avatar(app), 200, &PIXEL);
}

/// An open channel that takes a file, but not in its message box.
fn accepting(app: &App) -> Channel {
   app.without_upload_tray();
   let channel = app.server().channel().open();
   app.reply_with(
      Api::Other {
         method: Method::Post,
         path:   format!("/channels/{}/attachments", channel.id()),
      },
      200,
      &json!({"attachments": [{"id": 0, "upload_url": UPLOAD, "upload_filename": "up/quote"}]}),
   );
   app.web(UPLOAD, 200, &"");
   app.reply(
      Api::SendMessage {
         channel: channel.id(),
         content: String::new(),
      },
      200,
   );
   channel
}

scenario!(quotes_only_messages_with_text, |app| {
   let row = app.action();
   assert_eq!(row.label(), "Quote");
   assert!(row.shown_on(&Message::new(900).saying("hi")));
   assert!(!row.shown_on(&Message::new(901).file("a.png")));
});

scenario!(opens_the_dialog_with_the_quote, |app| {
   online(app);
   app.action().press(&Message::new(900).saying("hi"));

   let page = app.page();
   assert_eq!(page.title(), "Catch Them In 4K.");
   assert_eq!(page.buttons(), ["Export", "Send"]);
   assert_eq!(page.texts(), [
      "Saves/Sends the image as a GIF instead of a PNG"
   ]);
   assert_eq!(app.fetched(), [CSS, FONT, &avatar(app)]);
   assert!(app.toasts().is_empty(), "{:?}", app.toasts());
});

scenario!(draws_the_custom_emojis_of_a_message, |app| {
   online(app);
   let emoji = "https://cdn.discordapp.com/emojis/77.png?size=96";
   app.web_bytes(emoji, 200, &PIXEL);
   app.action()
      .press(&Message::new(900).saying("\u{65e5}\u{672c} <:one:77> b <a:one:77> c"));

   let fetched = app.fetched();
   assert_eq!(fetched.iter().filter(|url| *url == emoji).count(), 1);
   assert!(app.toasts().is_empty(), "{:?}", app.toasts());
});

scenario!(draws_the_systems_emojis, |app| {
   online(app);
   app.action()
      .press(&Message::new(900).saying("a\u{1f600}\u{1f600} \u{2764}\u{fe0f} 1 \u{1f1e8}\u{1f1e6}\u{1f1fa}"));

   assert_eq!(app.drawn_emojis(), [
      "\u{1f600}",
      "\u{2764}\u{fe0f}",
      "\u{1f1e8}\u{1f1e6}",
      "\u{1f1fa}"
   ]);
   assert!(app.toasts().is_empty(), "{:?}", app.toasts());
});

scenario!(puts_the_quote_into_the_message_box, |app| {
   online(app);
   let channel = app.server().channel().open();
   app.action()
      .press(&Message::new(900).saying("to be or not to be"));
   assert!(app.staged_files().is_empty());

   app.page().press(1);

   let staged = app.staged_files();
   let [(at, name, picture)] = &staged[..] else {
      panic!("not one file: {}", staged.len());
   };
   assert_eq!((*at, name.as_str()), (channel.id(), "to be or n - someone.png"));
   assert_eq!(&picture[1..4], b"PNG");
   assert!(
      app.raw_requests()
         .iter()
         .all(|request| request.method == "GET")
   );
   assert!(app.toasts().is_empty(), "{:?}", app.toasts());
});

scenario!(sends_the_quote_as_a_picture, |app| {
   online(app);
   let channel = accepting(app);
   app.action()
      .press(&Message::new(900).saying("to be or not to be"));

   app.page().press(1);

   let requests = app.raw_requests();
   let [.., reserve, put, message] = &requests[..] else {
      panic!("not a reservation, an upload and a message");
   };
   let body = |body: &[u8]| serde_json::from_slice::<Value>(body).expect("Discord gets JSON");
   assert_eq!(
      body(&reserve.body)["files"][0]["filename"],
      "to be or n - someone.png"
   );
   assert_eq!(put.url, UPLOAD);
   assert_eq!(put.headers, [(
      "Content-Type".to_owned(),
      "image/png".to_owned()
   )]);
   assert_eq!(&put.body[1..4], b"PNG");
   assert_eq!(
      &put.body[16..24],
      [0, 0, 4, 0xB0, 0, 0, 2, 0x58],
      "not 1200x600"
   );
   assert_eq!(message.url, format!("/channels/{}/messages", channel.id()));
   assert_eq!(
      body(&message.body)["attachments"],
      json!([{
         "id": "0",
         "filename": "to be or n - someone.png",
         "uploaded_filename": "up/quote",
      }])
   );
   assert!(app.toasts().is_empty(), "{:?}", app.toasts());
});

scenario!(says_when_the_quote_cannot_be_drawn, |app| {
   app.action().press(&Message::new(900).saying("hi"));

   assert_eq!(app.toasts(), ["Could not create the quote image"]);
   app.page().press(1);
   assert!(
      app.raw_requests()
         .iter()
         .all(|request| !request.url.contains("/attachments"))
   );
});

scenario!(
   sends_a_gif_with_the_watermark_as_it_was_left,
   storage = Some(r#"{"grayscale":false,"saveAsGif":true,"showWatermark":true}"#),
   |app| {
      online(app);
      accepting(app);
      app.action().press(&Message::new(900).saying("hi there"));

      let page = app.page();
      page.type_text(0, &"w".repeat(40));
      page.press(0);
      assert!(
         app.raw_requests()
            .iter()
            .all(|request| request.url != UPLOAD)
      );
      page.press(1);

      let requests = app.raw_requests();
      let put = requests
         .iter()
         .find(|request| request.url == UPLOAD)
         .expect("the quote is uploaded");
      assert_eq!(put.headers, [(
         "Content-Type".to_owned(),
         "image/gif".to_owned()
      )]);
      assert_eq!(&put.body[..10], b"GIF89a\xB0\x04\x58\x02");
      let message = requests.last().expect("the quote is posted");
      let body = serde_json::from_slice::<Value>(&message.body).expect("Discord gets JSON");
      assert_eq!(body["attachments"][0]["filename"], "hi there - someone.gif");
      assert!(app.toasts().is_empty(), "{:?}", app.toasts());
   }
);

scenario!(posts_nothing_when_the_upload_fails, |app| {
   online(app);
   let channel = accepting(app);
   app.web(UPLOAD, 500, &"");
   app.action().press(&Message::new(900).saying("hi"));

   app.page().press(1);

   assert_eq!(app.toasts(), [
      "Could not send the quote: the upload failed (HTTP 500)"
   ]);
   let messages = format!("/channels/{}/messages", channel.id());
   assert!(
      app.raw_requests()
         .iter()
         .all(|request| request.url != messages)
   );
});
