use phoenix_runtime::{
   MountSlot,
   Surface,
};
use plugin_harness::{
   App,
   Change,
   scenario,
};

/// Picks the real platform, which the client shows, then the spoofed one.
fn press(app: &App) {
   app.buttons(MountSlot::AccountActions)[0].press();
   app.buttons(MountSlot::AccountActions)[0].press();
}

scenario!(
   a_pick_reconnects_after_a_yes_only,
   offers = Surface::Presence,
   |app| {
      assert_eq!(app.pickers(), 0, "asked without a pick");

      press(app);
      app.wait_until("the plugin asks", |app| app.pickers() == 1);
      assert_eq!(app.reconnects(), 0, "reconnected without a yes");

      app.pick(1);
      press(app);
      app.wait_until("the plugin asks again", |app| app.pickers() == 2);
      assert_eq!(app.reconnects(), 0, "reconnected after a no");

      app.pick(0);
      press(app);
      app.wait_until("the client reconnects", |app| app.reconnects() == 1);
   }
);

scenario!(
   a_call_is_asked_about,
   offers = Surface::Presence,
   |app| {
      app.join_voice(app.server());
      press(app);
      app.wait_until("the plugin asks", |app| app.pickers() == 1);
      assert!(app.asked("Leave your call?"), "the call went unmentioned");
      assert_eq!(app.reconnects(), 0);
   }
);

scenario!(
   a_pick_outside_a_call_reconnects_at_once,
   offers = Surface::Presence,
   |app| {
      app.change(Change::Voice {
         user:    app.me(),
         channel: None,
      });
      press(app);
      app.wait_until("the client reconnects", |app| app.reconnects() == 1);
      assert_eq!(app.pickers(), 0, "asked outside of a call");
   }
);
