use phoenix_runtime::MenuSide;
use plugin_harness::{
   Api,
   Message,
   Placement,
   scenario,
};

const SUPPRESS: &str = "Suppress Embeds";
const UNSUPPRESS: &str = "Unsuppress Embeds";

const fn edit(suppressed: bool) -> Api {
   Api::SuppressEmbeds {
      channel: 500,
      message: 900,
      suppressed,
   }
}

scenario!(sits_by_discords_own_rows, |app| {
   let place = app.host().desktop().then(|| Placement {
      side: MenuSide::Before,
      row:  "delete".to_owned(),
   });
   assert_eq!(app.action().place(), place);
});

scenario!(shows_only_where_embeds_can_change, |app| {
   let (hide, show) = (app.action_labeled(SUPPRESS), app.action_labeled(UNSUPPRESS));
   let (with, hidden, plain) = (
      Message::new(900).embed(),
      Message::new(901).suppressed(),
      Message::new(902),
   );
   assert!(hide.shown_on(&with));
   assert!(!show.shown_on(&with));
   assert!(show.shown_on(&hidden));
   assert!(!hide.shown_on(&hidden));
   assert!(!hide.shown_on(&plain));
   assert!(!show.shown_on(&plain));
});

scenario!(suppresses_embeds, |app| {
   app.reply(edit(true), 200);
   app.action_labeled(SUPPRESS)
      .press(&Message::new(900).in_channel(500).embed());
   assert_eq!(app.requests(), [edit(true)]);
   // The message itself shows that it worked.
   assert_eq!(app.toasts(), [""; 0]);
});

scenario!(shows_suppressed_embeds_again, |app| {
   app.reply(edit(false), 200);
   app.action_labeled(UNSUPPRESS)
      .press(&Message::new(900).in_channel(500).suppressed());
   assert_eq!(app.requests(), [edit(false)]);
   assert_eq!(app.toasts(), [""; 0]);
});

scenario!(says_when_permission_is_missing, |app| {
   app.reply(edit(true), 403);
   app.action_labeled(SUPPRESS)
      .press(&Message::new(900).in_channel(500).embed());
   assert_eq!(app.toasts(), [
      "Could not update embeds (missing permission)"
   ]);
});
