use phoenix_runtime::MenuSide;
use plugin_harness::{
   Api,
   App,
   Event,
   Message,
   Placement,
   Read,
   Received,
   scenario,
};

const HIDE: &str = "Hide message";

fn message(id: u64) -> Message {
   Message::new(id).in_channel(500).saying(&id.to_string())
}

fn hide(app: &App, id: u64) {
   app.action_labeled(HIDE).press(&message(id));
}

/// What is left of a page of `ids`.
fn page(app: &App, ids: impl IntoIterator<Item = u64>) -> Vec<String> {
   let sent = ids.into_iter().map(message).collect::<Vec<_>>();
   let shown: Vec<Received> = app.reads(Read::Messages { channel: 500 }, &sent);
   shown.iter().map(|one| one.content().to_owned()).collect()
}

scenario!(sits_by_discords_own_delete, |app| {
   let place = app.host().desktop().then(|| Placement {
      side: MenuSide::After,
      row:  "delete".to_owned(),
   });
   assert_eq!(app.action_labeled(HIDE).place(), place);
});

scenario!(hides_without_telling_discord, |app| {
   hide(app, 900);
   assert_eq!(app.dropped(), [900]);
   assert!(app.requests().is_empty());
});

scenario!(keeps_a_hidden_message_out_until_a_restart, |app| {
   hide(app, 900);
   assert_eq!(app.dropped(), [900]);
   assert_eq!(page(app, [901, 900, 899]), ["901", "899"]);
   assert!(app.receive(Event::MessageUpdate, &message(900)).is_none());
   assert!(app.receive(Event::MessageUpdate, &message(901)).is_some());

   app.restart();
   assert_eq!(page(app, [901, 900, 899]), ["901", "900", "899"]);
});

scenario!(fills_up_a_full_page, |app| {
   hide(app, 870);
   hide(app, 849);
   // The refill skips a hidden message too.
   app.reply_with(Api::Messages { channel: 500 }, 200, &[
      message(849),
      message(848),
      message(847),
   ]);

   let shown = page(app, (850..900).rev());

   assert_eq!(shown.len(), 50);
   assert!(!shown.contains(&"870".to_owned()));
   assert_eq!(shown[48..], ["850", "848"]);
});
