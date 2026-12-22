use plugin_harness::{
   App,
   Read,
   User,
   scenario,
};
use serde::{
   Deserialize,
   Serialize,
};

#[derive(Deserialize, Serialize)]
struct Profile {
   badges: Vec<Badge>,
}

#[derive(Deserialize, Serialize)]
struct Badge {
   id:              String,
   description:     String,
   icon:            String,
   simple_icon_url: String,
}

fn badge(description: &str, icon: &str, url: &str) -> Badge {
   Badge {
      id:              "1".to_owned(),
      description:     description.to_owned(),
      icon:            icon.to_owned(),
      simple_icon_url: url.to_owned(),
   }
}

fn shown(app: &App, user: User) -> Vec<String> {
   let profile = Profile {
      badges: vec![
         badge("Desktop", "phx_u_68747470", "https://assets.sunbird.tools/desktop.png"),
         badge("Nitro", "2ba85e8026a8614b640c2837bcdfe21b", ""),
      ],
   };
   app.reads::<Profile>(Read::Profile { user: user.id() }, &profile)
      .badges
      .into_iter()
      .map(|badge| badge.description)
      .collect()
}

scenario!(drops_a_badge_another_plugin_added, |app| {
   assert_eq!(shown(app, app.user()), ["Nitro"]);
});

scenario!(keeps_mod_badges_when_switched_off, |app| {
   app.setting("hideAll").switch(false);

   assert_eq!(shown(app, app.user()), ["Desktop", "Nitro"]);
});
