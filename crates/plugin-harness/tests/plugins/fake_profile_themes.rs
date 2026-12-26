use phoenix_runtime::Chosen;
use plugin_harness::{
   App,
   Host,
   Read,
   Surface,
   User,
   scenario,
};
use serde::{
   Deserialize,
   Serialize,
};

fn hidden(message: &str) -> String {
   let hidden = message
      .chars()
      .filter_map(|ch| char::from_u32(u32::from(ch) + 0xE0000))
      .collect::<String>();
   format!(" {hidden}")
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Profile {
   #[serde(default, skip_serializing_if = "Option::is_none")]
   bio:          Option<String>,
   #[serde(default, skip_serializing_if = "Option::is_none")]
   theme_colors: Option<Vec<u32>>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Viewed {
   #[serde(default)]
   user_profile:         Option<Profile>,
   #[serde(default, skip_serializing_if = "Option::is_none")]
   guild_member_profile: Option<Profile>,
   #[serde(default, skip_serializing_if = "Option::is_none")]
   user:                 Option<Profile>,
   #[serde(default, skip_serializing_if = "Option::is_none")]
   premium_type:         Option<u32>,
}

fn profile(bio: &str) -> Viewed {
   Viewed {
      user_profile: Some(Profile {
         bio:          Some(bio.to_owned()),
         theme_colors: None,
      }),
      premium_type: Some(0),
      ..Viewed::default()
   }
}

fn read(app: &App, user: User, answer: &Viewed) -> Viewed {
   app.reads(Read::Profile { user: user.id() }, answer)
}

scenario!(reads_colors_from_a_bio, |app| {
   let user = app.user();
   let got = read(app, user, &profile(&hidden("[#112233,#445566]")));

   assert_eq!(
      got.user_profile.unwrap().theme_colors,
      Some(vec![0x11_22_33, 0x44_55_66])
   );
   assert_eq!(got.premium_type, Some(2));
});

scenario!(keeps_nitro_colors_until_switched_off, |app| {
   let user = app.user();
   let mut answer = profile(&hidden("[#112233,#445566]"));
   answer.user_profile.as_mut().unwrap().theme_colors = Some(vec![1, 2]);
   answer.premium_type = Some(2);

   let kept = read(app, user, &answer);
   assert_eq!(kept.user_profile.unwrap().theme_colors, Some(vec![1, 2]));

   app.setting("nitroFirst").pick("false");
   let replaced = read(app, user, &answer);
   assert_eq!(
      replaced.user_profile.unwrap().theme_colors,
      Some(vec![0x11_22_33, 0x44_55_66])
   );
});

scenario!(keeps_the_color_source_across_restarts, |app| {
   let user = app.user();
   let mut answer = profile(&hidden("[#112233,#445566]"));
   answer.user_profile.as_mut().unwrap().theme_colors = Some(vec![1, 2]);
   app.setting("nitroFirst").pick("false");

   for _ in 0..2 {
      app.restart();
      let got = read(app, user, &answer);
      assert_eq!(
         got.user_profile.unwrap().theme_colors,
         Some(vec![0x11_22_33, 0x44_55_66])
      );
   }
});

scenario!(
   keeps_the_choice_of_the_older_switch,
   storage = None,
   settings = &[("nitroFirst", Chosen::Switch(false))],
   |app| {
      let user = app.user();
      let mut answer = profile(&hidden("[#112233,#445566]"));
      answer.user_profile.as_mut().unwrap().theme_colors = Some(vec![1, 2]);

      let got = read(app, user, &answer);
      assert_eq!(
         got.user_profile.unwrap().theme_colors,
         Some(vec![0x11_22_33, 0x44_55_66])
      );
   }
);

scenario!(falls_back_to_the_user_bio, |app| {
   let user = app.user();
   let mut answer = profile(&hidden("[#112233,#445566]"));
   answer.guild_member_profile = Some(Profile {
      bio:          Some("plain text".to_owned()),
      theme_colors: None,
   });

   let got = read(app, user, &answer);
   assert_eq!(
      got.user_profile.unwrap().theme_colors,
      Some(vec![0x11_22_33, 0x44_55_66])
   );
   assert_eq!(
      got.guild_member_profile.unwrap().theme_colors,
      Some(vec![0x11_22_33, 0x44_55_66])
   );
});

scenario!(leaves_plain_bios_alone, |app| {
   let user = app.user();
   let got = read(app, user, &profile("just a bio"));

   assert_eq!(got.user_profile.unwrap().theme_colors, None);
   assert_eq!(got.premium_type, Some(0));
});

scenario!(copies_the_colors_from_its_page, |app| {
   assert_eq!(app.setting("copy").title(), "Copy 3y3");
   app.setting("primaryColor").text("#112233");
   app.setting("accentColor").text("#445566");
   app.setting("copy").press();

   assert_eq!(app.copied(), [hidden("[#112233,#445566]")]);
   assert_eq!(app.toasts(), ["Copied to clipboard!"]);
});

scenario!(shows_a_profile_in_the_picked_colors, |app| {
   assert!(app.settings_card(Some("preview")).is_none());
   if matches!(app.host(), Host::Android) {
      return;
   }
   app.offers(Surface::SettingsPages);
   app.restart();
   let card = || app.settings_card(Some("preview")).expect("the card");
   app.wait_until("the user on the card", |_| !card().texts().is_empty());
   assert_eq!(card().texts(), ["me", "me"]);
   assert_eq!(card().images().len(), 1);
   app.setting("primaryColor").text("#112233");
   app.setting("accentColor").text("#445566");
   assert_eq!(card().backgrounds(), [
      "#112233 #445566",
      "#00000099",
      "#112233"
   ]);
});

scenario!(separates_guild_colors_and_keeps_real_ones, |app| {
   let user = app.user();
   let mut answer = profile(&hidden("[#112233,#445566]"));
   answer.guild_member_profile = Some(Profile {
      bio:          Some(hidden("[#abc,#fed]")),
      theme_colors: None,
   });
   let got = read(app, user, &answer);
   assert_eq!(
      got.user_profile.unwrap().theme_colors,
      Some(vec![0x11_22_33, 0x44_55_66])
   );
   assert_eq!(
      got.guild_member_profile.unwrap().theme_colors,
      Some(vec![0xABC, 0xFED])
   );
   answer.guild_member_profile.as_mut().unwrap().theme_colors = Some(vec![1, 2]);
   let got = read(app, user, &answer);
   assert_eq!(
      got.user_profile.unwrap().theme_colors,
      Some(vec![0x11_22_33, 0x44_55_66])
   );
   assert_eq!(
      got.guild_member_profile.unwrap().theme_colors,
      Some(vec![1, 2])
   );
});

scenario!(
   skips_invalid_tags_and_accepts_an_explicitly_null_profile,
   |app| {
      let user = app.user();
      let mut answer = Viewed {
         user: Some(Profile {
            bio: Some(hidden("[##1,#2][#0000001,#abc]")),
            ..Profile::default()
         }),
         ..Viewed::default()
      };
      assert!(read(app, user, &answer).user_profile.is_none());
      answer.user.as_mut().unwrap().bio = Some(hidden("[#bad[#123456,#abc]"));
      assert_eq!(
         read(app, user, &answer).user_profile.unwrap().theme_colors,
         Some(vec![0x12_34_56, 0xABC])
      );
   }
);

scenario!(rejects_invalid_editor_colors_without_copying, |app| {
   // The pickers refuse them and keep the last good color.
   app.setting("primaryColor").text("#112233");
   app.setting("accentColor").text("#445566");
   for bad in ["abc", "##123456", "+12345", "0000000"] {
      app.setting("primaryColor").text(bad);
      let before = app.copied().len();
      app.setting("copy").press();
      let copied = app.copied();
      assert_eq!(copied.len(), before + 1, "{bad}");
      assert!(
         copied.iter().all(|text| *text == hidden("[#112233,#445566]")),
         "{bad} was copied"
      );
   }
});
