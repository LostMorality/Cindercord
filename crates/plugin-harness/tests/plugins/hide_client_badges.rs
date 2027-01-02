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
   #[serde(default, skip_serializing_if = "Option::is_none")]
   mod_source:      Option<String>,
}

fn badge(description: &str, icon: &str, url: &str) -> Badge {
   Badge {
      id:              "1".to_owned(),
      description:     description.to_owned(),
      icon:            icon.to_owned(),
      simple_icon_url: url.to_owned(),
      mod_source:      None,
   }
}

fn from(source: &str, description: &str) -> Badge {
   Badge {
      mod_source: Some(source.to_owned()),
      ..badge(
         description,
         "phx_u_68747471",
         "https://assets.sunbird.tools/other.png",
      )
   }
}

fn shown(app: &App, user: User) -> Vec<String> {
   let profile = Profile {
      badges: vec![
         badge("Desktop", "phx_u_68747470", "https://assets.sunbird.tools/desktop.png"),
         from("Vencord", "Vencord Contributor"),
         from("Equicord", "Equicord Donor"),
         from("Aliucord", "Aliucord Contributor"),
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

scenario!(hides_each_kind_by_its_own_switch, |app| {
   app.setting("hideAll").switch(false);
   assert_eq!(shown(app, app.user()), ["Nitro"]);

   app.setting("hidePlugins").switch(false);
   assert_eq!(shown(app, app.user()), ["Desktop", "Nitro"]);

   app.setting("hideVencord").switch(false);
   app.setting("hideOtherMods").switch(false);
   assert_eq!(shown(app, app.user()), [
      "Desktop",
      "Vencord Contributor",
      "Aliucord Contributor",
      "Nitro"
   ]);
});

scenario!(keeps_only_vencord_and_equicord_contributors, |app| {
   app.setting("keepContributors").switch(true);

   assert_eq!(shown(app, app.user()), ["Vencord Contributor", "Nitro"]);
});

scenario!(shares_whether_to_leave_out_the_donor_lists, |app| {
   assert_eq!(app.shared("blockDonorLists"), Some(false.into()));
   app.setting("blockDonorLists").switch(true);
   assert_eq!(app.shared("blockDonorLists"), Some(true.into()));
   app.setting("blockDonorLists").switch(false);
   assert_eq!(app.shared("blockDonorLists"), Some(false.into()));
});
