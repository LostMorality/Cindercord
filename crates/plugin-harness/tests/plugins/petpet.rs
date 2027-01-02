use std::{
   cell::RefCell,
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
};

use phoenix_runtime::{
   CommandOutcome,
   arguments::{
      Argument,
      Attachment,
      Value,
   },
};
use plugin_harness::{
   Api,
   App,
   Channel,
   Method,
   scenario,
};
use serde_json::json;

const PICTURE: &str = "https://pictures.example/fox.bmp";
const UPLOAD: &str = "https://uploads.example/petpet.gif?upload_id=secret";
const OTHER: u64 = 4_000_000_000_000_000_001;
const SWITCHED: &str = "You switched accounts, so the gif was not sent.";
/// A GIF of one clear pixel.
const CLEAR: [u8; 43] = [
   0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00,
   0xFF, 0xFF, 0xFF, 0x21, 0xF9, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2C, 0x00, 0x00, 0x00, 0x00,
   0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x01, 0x44, 0x00, 0x3B, 0x00,
];

/// A BMP `side` pixels square, every pixel its own color.
fn picture(side: u32) -> Vec<u8> {
   let mut file = Vec::new();
   let size = 54 + side * side * 4;
   file.extend(b"BM");
   for word in [
      size,
      0,
      54,
      40,
      side,
      side,
      1 | 32 << 16,
      0,
      size - 54,
      0,
      0,
      0,
      0,
   ] {
      file.extend(word.to_le_bytes());
   }
   for y in 0..side {
      for x in 0..side {
         let part = |at: u32| u8::try_from(at * 255 / side).expect("a color");
         file.extend([part(x), part(y), part((x + y) / 2), 0]);
      }
   }
   file
}

fn picked(name: &str, value: Value) -> Argument {
   Argument {
      name: name.to_owned(),
      value,
   }
}

fn attached(filename: &str, bytes: Vec<u8>) -> Argument {
   picked(
      "image",
      Value::Attachment(Attachment {
         filename: filename.to_owned(),
         content_type: String::new(),
         bytes,
      }),
   )
}

fn url() -> Argument {
   picked("url", Value::Text(PICTURE.to_owned()))
}

/// An open channel whose message box can't be given files, with the hand and
/// the picture to fetch.
fn ready(app: &App) -> Channel {
   app.without_upload_tray();
   served(app)
}

fn served(app: &App) -> Channel {
   for at in 0..10 {
      app.web_bytes(
         &format!("https://raw.githubusercontent.com/VenPlugs/petpet/main/frames/pet{at}.gif"),
         200,
         &CLEAR,
      );
   }
   app.web_bytes(PICTURE, 200, &picture(300));
   app.server().channel().open()
}

fn has_page(app: &App) -> bool {
   catch_unwind(AssertUnwindSafe(|| app.page().title().to_owned())).is_ok()
}

/// Runs the command and returns what it says in the chat.
fn told(app: &App, picked: Vec<Argument>) -> String {
   let said = RefCell::new(Vec::new());
   assert_eq!(app.command_with("petpet", picked), CommandOutcome::Nothing);
   app.wait_until("the answer", |app| {
      said.borrow_mut().extend(app.enqueued(|_| {}));
      !said.borrow().is_empty()
   });
   assert_eq!(app.toasts(), Vec::<String>::new());
   let said = said.into_inner();
   assert_eq!(said.len(), 1);
   said[0]["content"].as_str().expect("text").to_owned()
}

/// Runs the command until it shows the gif or says why not.
fn run(app: &App, picked: Vec<Argument>) {
   let said = app.toasts().len();
   assert_eq!(app.command_with("petpet", picked), CommandOutcome::Nothing);
   app.wait_until("the gif", |app| app.toasts().len() > said || has_page(app));
}

fn count(file: &[u8], part: &[u8]) -> usize {
   file
      .windows(part.len())
      .filter(|window| *window == part)
      .count()
}

scenario!(puts_the_gif_into_the_message_box, |app| {
   let channel = served(app);
   assert_eq!(app.command_with("petpet", vec![url()]), CommandOutcome::Nothing);
   let staged = RefCell::new(Vec::new());
   app.wait_until("the gif", |app| {
      staged.borrow_mut().extend(app.staged_files());
      !staged.borrow().is_empty()
   });

   assert_eq!(app.toasts(), Vec::<String>::new());
   assert!(!has_page(app));
   let staged = staged.into_inner();
   let [(at, name, gif)] = &staged[..] else {
      panic!("not one file: {}", staged.len());
   };
   assert_eq!((*at, name.as_str()), (channel.id(), "petpet.gif"));
   assert_eq!(gif[..6], *b"GIF89a");
   assert!(
      app.raw_requests()
         .iter()
         .all(|request| request.method == "GET")
   );
});

scenario!(pets_an_attached_image, |app| {
   let _channel = served(app);
   let image = attached("fox.bmp", picture(8));
   assert_eq!(app.command_with("petpet", vec![image]), CommandOutcome::Nothing);
   app.wait_until("the gif", |app| !app.staged_files().is_empty());
   assert_eq!(app.toasts(), Vec::<String>::new());
});

scenario!(makes_a_gif_and_sends_it_once_you_say_so, |app| {
   let channel = ready(app);
   app.reply_with(
      Api::Other {
         method: Method::Post,
         path:   format!("/channels/{}/attachments", channel.id()),
      },
      200,
      &json!({"attachments": [{"upload_url": UPLOAD, "upload_filename": "up/petpet.gif"}]}),
   );
   app.web(UPLOAD, 200, &"");
   app.reply(
      Api::SendMessage {
         channel: channel.id(),
         content: String::new(),
      },
      200,
   );

   run(app, vec![
      picked("delay", Value::Integer(44)),
      picked("resolution", Value::Integer(100)),
      url(),
   ]);

   assert_eq!(app.toasts(), Vec::<String>::new());
   assert!(
      app.raw_requests()
         .iter()
         .all(|request| request.method == "GET")
   );
   assert_eq!(app.page().title(), "petpet.gif");
   assert_eq!(app.page().buttons(), ["Cancel", "Send"]);
   app.page().press(1);

   let requests = app.raw_requests();
   let put = requests
      .iter()
      .find(|request| request.method == "PUT")
      .expect("the gif is uploaded");
   assert_eq!(put.url, UPLOAD);
   assert_eq!(put.body[..10], *b"GIF89a\x64\0\x64\0");
   // Each frame: cleared after it, 4 hundredths of a second, 255 as clear.
   assert_eq!(count(&put.body, &[0x21, 0xF9, 4, 0b1001, 4, 0, 255, 0]), 10);
   assert_eq!(count(&put.body, b"NETSCAPE2.0"), 1);
   let message = requests.last().expect("a message");
   assert_eq!(
      serde_json::from_slice::<serde_json::Value>(&message.body).expect("JSON"),
      json!({
         "content": "",
         "attachments": [
            {"id": "0", "filename": "petpet.gif", "uploaded_filename": "up/petpet.gif"}
         ],
      })
   );
   assert_eq!(app.toasts(), Vec::<String>::new());
});

scenario!(sends_nothing_when_canceled, |app| {
   let _channel = ready(app);

   run(app, vec![url()]);
   app.page().press(0);

   assert!(
      app.raw_requests()
         .iter()
         .all(|request| request.method == "GET")
   );
});

scenario!(refuses_what_it_cannot_make, |app| {
   let _channel = ready(app);

   assert_eq!(told(app, Vec::new()), "No Image specified!");
   assert_eq!(
      told(app, vec![picked("delay", Value::Integer(10)), url()]),
      "Delay must be at least 20."
   );
   assert_eq!(
      told(app, vec![attached("notes.txt", Vec::new())]),
      "Upload is not an image"
   );
});

scenario!(says_when_the_image_does_not_load, |app| {
   let _channel = ready(app);
   app.web(PICTURE, 404, &"");

   assert_eq!(
      told(app, vec![url()]),
      format!("An error occurred while loading {PICTURE}. Check the console for more info.")
   );
});

scenario!(takes_the_avatar_of_a_person, |app| {
   let _channel = ready(app);
   let user = app.user().id();
   let avatar = format!(
      "https://cdn.discordapp.com/embed/avatars/{}.png",
      (user >> 22) % 6
   );
   app.web_bytes(&avatar, 200, &picture(64));

   run(app, vec![picked("user", Value::User(user))]);

   assert!(app.fetched().contains(&avatar));
   assert_eq!(app.page().title(), "petpet.gif");
});

scenario!(takes_the_default_avatar_by_the_old_number, |app| {
   const BOT: u64 = 155149108183695360;
   let _channel = ready(app);
   app.reply_with(
      Api::Other {
         method: Method::Get,
         path:   format!("/users/{BOT}"),
      },
      200,
      &json!({"id": BOT.to_string(), "username": "bot", "discriminator": "3868", "avatar": null}),
   );
   let avatar = "https://cdn.discordapp.com/embed/avatars/3.png";
   app.web_bytes(avatar, 200, &picture(64));

   run(app, vec![picked("user", Value::User(BOT))]);

   assert!(app.fetched().contains(&avatar.to_owned()));
   assert_eq!(app.page().title(), "petpet.gif");
});

scenario!(says_when_the_person_is_unknown, |app| {
   const NOBODY: u64 = 155149108183695361;
   let _channel = ready(app);
   app.reply_with(
      Api::Other {
         method: Method::Get,
         path:   format!("/users/{NOBODY}"),
      },
      404,
      &json!({"message": "Unknown User"}),
   );

   assert_eq!(
      told(app, vec![picked("user", Value::User(NOBODY))]),
      "Failed to fetch user. Check the console for more info."
   );
});

scenario!(reads_a_large_picture_in_steps, |app| {
   let _channel = ready(app);
   app.web_bytes(PICTURE, 200, &picture(2500));

   run(app, vec![url()]);

   assert_eq!(app.toasts(), Vec::<String>::new());
   assert_eq!(app.page().title(), "petpet.gif");
});

scenario!(refuses_a_picture_too_large_to_read, |app| {
   let _channel = ready(app);
   let mut huge = picture(1);
   huge[18..22].copy_from_slice(&6000_u32.to_le_bytes());
   huge[22..26].copy_from_slice(&6000_u32.to_le_bytes());
   app.web_bytes(PICTURE, 200, &huge);

   assert_eq!(
      told(app, vec![url()]),
      format!("An error occurred while loading {PICTURE}. Check the console for more info.")
   );
});

scenario!(sends_nothing_as_an_account_switched_to_before_send, |app| {
   let _channel = ready(app);
   app.accounts(app.me(), true);
   run(app, vec![url()]);
   app.accounts(OTHER, true);
   app.page().press(1);

   assert!(
      app.raw_requests()
         .iter()
         .all(|request| request.method == "GET")
   );
   assert_eq!(app.toasts(), [SWITCHED]);
});

scenario!(asks_nothing_of_an_account_switched_to_meanwhile, |app| {
   let _channel = ready(app);
   app.accounts(app.me(), true);
   app.switch_on_fetch(OTHER);
   run(app, vec![url()]);

   assert_eq!(app.toasts(), [SWITCHED]);
   assert!(!has_page(app));
});

scenario!(draws_a_picture_of_countless_colors, |app| {
   let _channel = ready(app);
   let mut noise = picture(128);
   let mut state = 1_u32;
   for part in &mut noise[54..] {
      state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
      *part = state.to_be_bytes()[0];
   }
   app.web_bytes(PICTURE, 200, &noise);

   run(app, vec![url()]);

   assert_eq!(app.toasts(), Vec::<String>::new());
   assert_eq!(app.page().title(), "petpet.gif");
});
