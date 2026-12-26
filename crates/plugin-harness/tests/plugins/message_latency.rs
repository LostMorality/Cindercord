use phoenix_runtime::{
   Decoration,
   Rendered,
};
use plugin_harness::{
   App,
   Event,
   Host,
   Message,
   scenario,
};

/// A snowflake made `ms` milliseconds after Discord's epoch.
const fn at(ms: u64) -> u64 {
   ms << 22
}

/// The mark says `text` on hover, before the name, where a client has tooltips.
fn says(app: &App, mark: &Rendered, text: &str) {
   let [bars] = &mark.pieces[..] else {
      panic!("{} pieces", mark.pieces.len());
   };
   if matches!(app.host(), Host::Android | Host::Ios) {
      assert!(!mark.detail.before);
      return;
   }
   assert!(mark.detail.before && bars.detail.stacked);
   assert_eq!(bars.detail.tooltip.as_deref(), Some(text));
}

const SENT: u64 = 100_000_000_000;

scenario!(marks_a_message_that_took_seven_seconds, |app| {
   let id = at(SENT + 7_000);
   app.gateway(Event::MessageCreate, &Message::new(id).nonce(at(SENT)));
   let marks = app.decorations(Decoration::MessageMark, id);
   assert_eq!(marks.len(), 1);
   assert_eq!(marks[0].text(), "7 seconds");

   says(
      app,
      &marks[0],
      "This message was sent with a delay of 7 seconds.",
   );
   if marks[0].detail.before {
      // One red bar over two gray ones.
      let colors = marks[0].pieces[0].icons.iter().map(|icon| icon.color);
      assert_eq!(colors.collect::<Vec<_>>(), [
         Some(0xFF94_9BA4),
         Some(0xFFF2_3F43)
      ]);
   }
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

   says(
      app,
      &marks[0],
      "This user's clock is 1 minute and 5 seconds ahead.",
   );
});

scenario!(leaves_a_fast_message_alone, |app| {
   let id = at(SENT + 100);
   app.gateway(Event::MessageCreate, &Message::new(id).nonce(at(SENT)));
   assert_eq!(app.decorations(Decoration::MessageMark, id), []);
   assert_eq!(app.decorations(Decoration::MessageHeader, id), []);
});
