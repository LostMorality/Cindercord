use std::time::Duration;

use phoenix_runtime::Decoration;
use plugin_harness::{
   App,
   Message,
   scenario,
};

const FOOTER: &str = "text-footer";
const URL: &str = "https://cdn.discordapp.com/attachments/900/1/notes.txt";

fn tooltips(app: &App, name: &str, message: u64) -> Vec<String> {
   app.pins(name, message)
      .iter()
      .map(|pin| pin["tooltip"].as_str().expect("a tooltip").to_owned())
      .collect()
}

scenario!(puts_its_button_under_the_preview, |app| {
   let pins = app.pins(FOOTER, 900);
   assert_eq!(pins.len(), 1);
   assert_eq!(pins[0]["size"], 18);
   assert_eq!(pins[0]["tooltip"], "Copy File Contents");
});

scenario!(copies_the_file_and_says_so_for_two_seconds, |app| {
   app.web_bytes(URL, 200, "\u{feff}hé\nllo".as_bytes());
   app.cache_message(&Message::new(900).file("notes.txt"));
   app.press_pin(FOOTER, 900);

   app.wait_until("it copies", |app| !app.copied().is_empty());
   assert_eq!(app.copied(), ["hé\nllo"]);
   assert_eq!(app.fetched(), [URL]);
   assert_eq!(tooltips(app, FOOTER, 900), ["Copied!"]);
   assert_eq!(tooltips(app, FOOTER, 901), ["Copy File Contents"]);

   // A press on the check copies nothing.
   app.press_pin(FOOTER, 900);
   assert_eq!(app.copied().len(), 1);

   app.elapse(Duration::from_secs(3));
   app.wait_until("the button is back", |app| {
      tooltips(app, FOOTER, 900) == ["Copy File Contents"]
   });
});

scenario!(says_when_a_file_is_gone, |app| {
   app.web_bytes(URL, 404, b"");
   app.cache_message(&Message::new(900).file("notes.txt"));
   app.press_pin(FOOTER, 900);

   app.wait_until("it asks for the file", |app| app.fetched() == [URL]);
   assert!(app.copied().is_empty());
   assert_eq!(tooltips(app, FOOTER, 900), ["Copy File Contents"]);
});

scenario!(never_copies_the_wrong_one_of_several, |app| {
   let message = Message::new(900).file("a.txt").file("b.rs").file("c.png");
   app.cache_message(&message);
   app.press_pin(FOOTER, 900);
   assert!(app.copied().is_empty() && app.fetched().is_empty());

   app.draw_message(&message.decorated());
   assert!(app.decorations(Decoration::MessageMark, 900).is_empty());
   let pins = app.pins(FOOTER, 900);
   assert_eq!(pins.len(), 1);
   assert_eq!(pins[0]["under"], "text-*");
   assert_eq!(app.pins("text-whole-footer", 900).len(), 1);
   assert!(app.pins("text-whole-footer", 901).is_empty());
});

scenario!(copies_nothing_from_a_message_without_files, |app| {
   app.cache_message(&Message::new(900).file("c.png"));
   app.press_pin(FOOTER, 900);
   assert!(app.copied().is_empty() && app.fetched().is_empty());
});
