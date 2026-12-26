use plugin_harness::{
   Api,
   Method,
   scenario,
};
use serde_json::json;

fn read(path: &str) -> Api {
   Api::Other {
      method: Method::Get,
      path:   path.to_owned(),
   }
}

scenario!(the_settings_button_opens_the_picker, |app| {
   app.reply_with(
      read("/users/@me/guilds?limit=200"),
      200,
      &json!([
         { "id": "7", "name": "Seven", "owner": true, "permissions": "8" }
      ]),
   );
   app.reply_with(
      read("/guilds/7"),
      200,
      &json!({ "id": "7", "name": "Seven" }),
   );
   app.reply_with(
      read("/guilds/7/soundboard-sounds"),
      200,
      &json!({
         "items": [{ "sound_id": "70", "name": "airhorn", "volume": 1.0 }]
      }),
   );
   app.setting("openCloner").press();
   assert_eq!(app.page().title(), "Sound Cloner · Seven");
});
