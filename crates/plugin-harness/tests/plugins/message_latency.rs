use phoenix_runtime::{
   Decoration,
   HeldKeys,
};
use plugin_harness::{
   Event,
   Message,
   scenario,
};

/// A snowflake made `ms` milliseconds after Discord's epoch.
const fn at(ms: u64) -> u64 {
   ms << 22
}

const SENT: u64 = 100_000_000_000;

scenario!(marks_a_message_that_took_seven_seconds, |app| {
   let id = at(SENT + 7_000);
   app.gateway(Event::MessageCreate, &Message::new(id).nonce(at(SENT)));
   let marks = app.decorations(Decoration::MessageMark, id);
   assert_eq!(marks.len(), 1);
   assert_eq!(marks[0].text(), "7 seconds");

   let _ = app.click_on(&Message::new(id), HeldKeys::default(), Some(marks[0].decorator));
   assert_eq!(app.toasts(), [
      "This message was sent with a delay of 7 seconds."
   ]);
});

scenario!(tells_a_clock_that_is_ahead, |app| {
   let id = at(SENT);
   app.gateway(
      Event::MessageCreate,
      &Message::new(id).nonce(at(SENT + 65_000)),
   );
   let marks = app.decorations(Decoration::MessageMark, id);
   assert_eq!(marks.len(), 1);
   assert_eq!(marks[0].text(), "1 minute and 5 seconds");

   let _ = app.click_on(
      &Message::new(id),
      HeldKeys::default(),
      Some(marks[0].decorator),
   );
   assert_eq!(app.toasts(), [
      "This user's clock is 1 minute and 5 seconds ahead."
   ]);
});

scenario!(leaves_a_fast_message_alone, |app| {
   let id = at(SENT + 100);
   app.gateway(Event::MessageCreate, &Message::new(id).nonce(at(SENT)));
   assert_eq!(app.decorations(Decoration::MessageMark, id), []);
   assert_eq!(app.decorations(Decoration::MessageHeader, id), []);
});
