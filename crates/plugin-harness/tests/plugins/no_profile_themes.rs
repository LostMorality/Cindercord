use plugin_harness::{
   Event,
   Message,
   Read,
   scenario,
};
use serde_json::{
   Value,
   json,
};

fn profile(user: u64, themed: bool) -> Value {
   let mut profile = json!({
      "user": {
         "id": user.to_string(),
         "avatar_decoration_data": { "asset": "a_1" },
      },
      "user_profile": { "bio": "hi", "accent_color": 1, "profile_effect": { "id": "5" } },
      "guild_member_profile": { "guild_id": "7", "bio": "" },
   });
   if themed {
      for part in ["user_profile", "guild_member_profile"] {
         profile[part]["theme_colors"] = json!([1, 2]);
      }
   }
   profile
}

scenario!(strips_only_the_theme_from_someone_else, |app| {
   let user = app.user().id();
   let shown: Value = app.reads(Read::Profile { user }, &profile(user, true));

   assert_eq!(shown, profile(user, false));
});

scenario!(keeps_my_own_theme, |app| {
   let user = app.me();
   let shown: Value = app.reads(Read::Profile { user }, &profile(user, true));

   assert_eq!(shown, profile(user, true));
});

scenario!(keeps_decorations_on_everyone, |app| {
   for message in [Message::new(900), Message::new(901).by(app.me())] {
      let shown = app
         .receive(Event::MessageCreate, &message.decorated())
         .expect("Discord takes the message");
      assert!(shown.decorated());
   }
});
