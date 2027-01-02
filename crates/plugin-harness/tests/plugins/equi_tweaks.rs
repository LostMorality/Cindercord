use phoenix_runtime::{
   Chosen,
   CommandOutcome,
   Surface,
   Tweak,
};
use plugin_harness::{
   Api,
   Method,
   scenario,
};
use serde_json::json;

scenario!(holds_the_connection_links_without_a_switch, |app| {
   assert_eq!(app.tweaks(), [Tweak::ConnectionLinks]);
});

scenario!(
   the_switch_gives_the_own_card_its_buttons,
   storage = None,
   settings = &[("showYourOwnActivityButtons", Chosen::Switch(true))],
   |app| {
      assert_eq!(app.tweaks(), [Tweak::ConnectionLinks, Tweak::OwnActivityButtons]);
   }
);

scenario!(
   a_refresh_tells_discord_the_version_of_now,
   storage = None,
   settings = &[("refreshSlashCommands", Chosen::Switch(true))],
   |app| {
      let server = app.server();
      let _channel = server.channel().open();
      app.reply_with(
         Api::Other {
            method: Method::Get,
            path:   format!("/guilds/{}/application-command-index", server.id()),
         },
         200,
         &json!({"applications": [], "application_commands": [], "version": "1234"}),
      );
      let told = app.enqueued(|app| {
         assert_eq!(app.command("refresh-commands", ""), CommandOutcome::Nothing);
      });
      let [index, said] = &told[..] else {
         panic!("{told:?}");
      };
      assert_eq!(*index, json!({"guild_id": server.id().to_string(), "version": "1234"}));
      assert_eq!(said["content"], "Slash Commands refreshed successfully.");
   }
);

scenario!(
   a_refresh_that_fails_says_so,
   storage = None,
   settings = &[("refreshSlashCommands", Chosen::Switch(true))],
   |app| {
      let _channel = app.dm().open();
      assert_eq!(app.command("refresh-commands", ""), CommandOutcome::Nothing);
      let said = app.added().expect("the answer shows in the chat");
      assert_eq!(said.content(), "Failed to refresh commands. Check console for details.");
   }
);

scenario!(
   the_open_gif_picker_types,
   offers = Surface::Composer,
   |app| {
      phoenix_runtime::set_setting("equi-tweaks", "gifPickerTyping", Chosen::Switch(true));
      let channel = app.server().channel().open().id();
      let typing = Api::Other {
         method: Method::Post,
         path:   format!("/channels/{channel}/typing"),
      };
      app.reply(typing.clone(), 204);
      app.composer_event("gif-picker", &json!({"open": true}));
      app.wait_until("the plugin types", |app| app.requests() == [typing.clone()]);
      app.composer_event("gif-picker", &json!({"open": false}));
      assert_eq!(app.requests(), [typing]);
   }
);
