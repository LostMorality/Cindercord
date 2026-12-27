use phoenix_runtime::{
   Chosen,
   MountSlot,
   Surface,
   gateway::{
      SendAction,
      observe_send,
   },
};
use plugin_harness::{
   App,
   Keys,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const NOTHING: [bool; 3] = [false; 3];

/// The voice state update the client sends for `channel`, as the plugin leaves
/// it. `real` is what the account does itself: mute, deafen and camera.
fn sent(channel: Option<u64>, real: [bool; 3]) -> Value {
   let frame = json!({ "op": 4, "d": {
      "guild_id": "5",
      "channel_id": channel.map(|id| id.to_string()),
      "self_mute": real[0],
      "self_deaf": real[1],
      "self_video": real[2],
      "flags": 2,
   } });
   match observe_send(&frame.to_string()) {
      SendAction::Pass => frame["d"].clone(),
      SendAction::Replace(frame) => {
         let frame = serde_json::from_str::<Value>(&frame).expect("the frame is JSON");
         assert_eq!(frame["d"]["flags"], 2, "the rest got lost");
         frame["d"].clone()
      },
      SendAction::Drop => panic!("the voice state update was dropped"),
   }
}

/// What others see of an account in `channel` that does `real`.
fn seen(channel: u64, real: [bool; 3]) -> [bool; 3] {
   let data = sent(Some(channel), real);
   ["self_mute", "self_deaf", "self_video"].map(|key| data[key] == true)
}

fn labels(app: &App) -> Vec<String> {
   app.buttons(MountSlot::AccountActions)
      .iter()
      .map(|button| button.label().to_owned())
      .collect()
}

fn press(app: &App, at: usize) {
   app.buttons(MountSlot::AccountActions)[at].press();
}

fn keys() -> Keys {
   Keys::new("Q").ctrl().shift()
}

scenario!(
   each_fake_has_its_own_button,
   offers = Surface::Presence,
   |app| {
      let voice = app.server().channel().id();
      assert_eq!(labels(app), [
         "Turn On Fake Mute",
         "Turn On Fake Deafen",
         "Turn On Fake Camera"
      ]);
      assert_eq!(seen(voice, NOTHING), NOTHING);

      press(app, 1);
      assert_eq!(labels(app), [
         "Turn On Fake Mute",
         "Turn Off Fake Deafen",
         "Turn On Fake Camera"
      ]);
      assert_eq!(app.voice_resends(), 1);
      assert_eq!(seen(voice, NOTHING), [false, true, false], "only deafened");

      press(app, 2);
      assert_eq!(seen(voice, NOTHING), [false, true, true]);
      press(app, 1);
      press(app, 0);
      assert_eq!(seen(voice, NOTHING), [true, false, true]);
      assert_eq!(app.voice_resends(), 4);
   }
);

scenario!(
   what_is_real_stays_and_leaving_is_left_alone,
   offers = Surface::Presence,
   |app| {
      let voice = app.server().channel().id();
      press(app, 0);
      assert_eq!(seen(voice, [false, true, true]), [true, true, true]);
      assert_eq!(sent(None, NOTHING)["self_mute"], false);
      press(app, 0);
      assert_eq!(seen(voice, [true; 3]), [true; 3]);
   }
);

scenario!(
   a_stage_is_only_shown_deafened,
   offers = Surface::Presence,
   |app| {
      let server = app.server();
      let (stage, voice) = (server.stage().id(), server.channel().id());
      for at in 0..3 {
         press(app, at);
      }
      assert_eq!(seen(stage, NOTHING), [false, true, false]);
      assert_eq!(seen(voice, NOTHING), [true; 3]);

      // Made and turned into one while the fakes are on.
      for (event, id) in [("CHANNEL_CREATE", 900_u64), ("CHANNEL_UPDATE", voice)] {
         app.gateway_event(
            event,
            &json!({ "id": id.to_string(), "type": 13, "guild_id": server.id().to_string() }),
         );
         assert_eq!(seen(id, NOTHING), [false, true, false], "{event}");
      }
   }
);

scenario!(
   the_shortcut_brings_the_last_fakes_back,
   offers = Surface::Presence,
   |app| {
      let voice = app.server().channel().id();
      app.press_shortcut(&keys());
      assert_eq!(seen(voice, NOTHING), [true, true, false]);
      app.press_shortcut(&keys());
      assert_eq!(seen(voice, NOTHING), NOTHING);

      press(app, 2);
      app.press_shortcut(&keys());
      assert_eq!(seen(voice, NOTHING), NOTHING);
      app.restart();
      app.press_shortcut(&keys());
      assert_eq!(seen(voice, NOTHING), [false, false, true]);

      // Ctrl+Shift+M is Discord's own.
      assert_eq!(app.shortcuts(), [keys()]);
      app.setting("keybind").switch(false);
      assert!(app.shortcuts().is_empty());
   }
);

scenario!(
   turning_it_off_shows_what_is_real,
   offers = Surface::Presence,
   |app| {
      let voice = app.server().channel().id();
      app.turn(false);
      assert_eq!(app.voice_resends(), 0, "nothing was faked");
      app.turn(true);
      press(app, 1);
      app.turn(false);
      assert_eq!(app.voice_resends(), 2);
      assert_eq!(seen(voice, NOTHING), NOTHING);
      app.turn(true);
      assert_eq!(seen(voice, NOTHING), NOTHING);
   }
);

scenario!(
   another_account_starts_without_fakes,
   offers = Surface::Presence,
   |app| {
      let voice = app.server().channel().id();
      press(app, 0);
      phoenix_runtime::wasm::host()
         .expect("the host runs")
         .account_switched(42);
      app.wait_until("the fakes go off", |app| app.voice_resends() == 2);
      assert_eq!(seen(voice, NOTHING), NOTHING);
      assert_eq!(labels(app)[0], "Turn On Fake Mute");
   }
);

scenario!(
   a_hidden_button_comes_back_in_its_place,
   offers = Surface::Presence,
   |app| {
      app.setting("showMute").switch(false);
      assert_eq!(labels(app), ["Turn On Fake Deafen", "Turn On Fake Camera"]);
      app.setting("showMute").switch(true);
      assert_eq!(labels(app)[0], "Turn On Fake Mute");
   }
);

scenario!(
   the_old_settings_carry_over,
   storage = None,
   settings = &[
      ("showButton", Chosen::Switch(false)),
      ("enableKeybind", Chosen::Switch(false)),
   ],
   |app| {
      assert_eq!(labels(app), ["Turn On Fake Mute", "Turn On Fake Camera"]);
      assert!(app.shortcuts().is_empty());

      // Only once.
      app.setting("showDeafen").switch(true);
      app.restart();
      assert_eq!(labels(app).len(), 3);
   }
);

scenario!(a_client_that_cannot_resend_says_so_once, |app| {
   press(app, 0);
   press(app, 0);
   assert_eq!(app.toasts(), [
      "Smokescreen: shows to others the next time your voice state changes"
   ]);
});

fn icons(app: &App) -> Vec<String> {
   app.buttons(MountSlot::AccountActions)
      .iter()
      .map(|button| button.svg().expect("an icon").to_owned())
      .collect()
}

scenario!(the_icon_style_redraws_the_buttons, |app| {
   let ghosts = icons(app);
   app.setting("iconStyle").pick("mask");
   let masks = icons(app);
   assert_eq!(masks.len(), 3);
   assert!(ghosts.iter().zip(&masks).all(|(ghost, mask)| ghost != mask));
   app.setting("iconStyle").pick("ghost");
   assert_eq!(icons(app), ghosts);
});
