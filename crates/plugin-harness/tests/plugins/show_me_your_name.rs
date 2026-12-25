use phoenix_runtime::{
   Chosen,
   Decoration,
};
use plugin_harness::{
   App,
   Host,
   User,
   scenario,
};

/// Whether message headers take the names. The member list has only the first
/// of them there, and elsewhere all of them.
fn headers(app: &App) -> bool {
   matches!(app.host(), Host::Windows | Host::Linux)
}

fn drawn(app: &App, spot: Decoration, user: User) -> Vec<String> {
   app.decorations(spot, user.id())
      .iter()
      .map(|piece| piece.text().to_owned())
      .collect()
}

/// What the plugin writes after `user`'s name where it shows all of them.
fn after_name(app: &App, user: User) -> Vec<String> {
   if headers(app) {
      drawn(app, Decoration::AuthorName, user)
   } else {
      drawn(app, Decoration::MemberName, user)
   }
}

scenario!(shows_the_username_of_someone_with_a_nickname, |app| {
   let user = app.user();
   let server = app.server();
   server.member(user).nickname("Nick");
   let _channel = server.channel().open();

   assert_eq!(after_name(app, user), [format!("(@{})", user.username())]);
});

scenario!(shows_the_username_of_someone_with_a_display_name, |app| {
   let user = app.user();
   user.display_name("Someone Else");

   assert_eq!(after_name(app, user), [format!("(@{})", user.username())]);
});

scenario!(shows_a_display_name_behind_a_nickname, |app| {
   let user = app.user();
   user.display_name("Someone Else");
   let server = app.server();
   server.member(user).nickname("Nick");
   let _channel = server.channel().open();

   assert_eq!(after_name(app, user), [format!(
      "[Someone Else](@{})",
      user.username()
   )]);
});

scenario!(writes_only_the_first_name_in_the_member_list, |app| {
   if !headers(app) {
      return;
   }
   let user = app.user();
   user.display_name("Someone Else");
   // Discord shows the first one there already.
   assert!(drawn(app, Decoration::MemberName, user).is_empty());

   app.setting("includedNames").text("({user}) {display}");

   assert_eq!(drawn(app, Decoration::MemberName, user), [user.username()]);
});

scenario!(shows_a_matching_username_only_when_set_to, |app| {
   let user = app.user();
   user.display_name(&user.username().to_uppercase());
   assert!(after_name(app, user).is_empty());

   app.setting("removeDuplicates").switch(false);

   assert_eq!(after_name(app, user), [format!("(@{})", user.username())]);
});

scenario!(writes_the_username_in_the_style_picked, |app| {
   let user = app.user();
   user.display_name("Someone Else");

   app.setting("includedNames").text("{display} @{user}");

   assert_eq!(after_name(app, user), [format!("@{}", user.username())]);
});

scenario!(
   keeps_the_style_an_older_version_was_set_to,
   storage = None,
   settings = &[("style", Chosen::Text("at".to_owned()))],
   |app| {
      let user = app.user();
      user.display_name("Someone Else");

      assert_eq!(after_name(app, user), [format!("@{}", user.username())]);
   }
);

scenario!(leaves_the_member_list_alone_when_switched_off, |app| {
   let user = app.user();
   user.display_name("Someone Else");
   app.setting("includedNames").text("{user}");
   assert_eq!(drawn(app, Decoration::MemberName, user), [user.username()]);

   app.setting("memberList").switch(false);

   assert!(drawn(app, Decoration::MemberName, user).is_empty());
});

scenario!(offers_a_nickname_on_other_people, |app| {
   let rows = app.user_actions();
   if matches!(app.host(), Host::Android | Host::Ios) {
      assert!(rows.is_empty());
      return;
   }
   let user = app.user();
   let shown = rows
      .iter()
      .filter(|row| row.shown_on(user))
      .map(|row| row.label())
      .collect::<Vec<_>>();
   assert_eq!(shown, ["Add SMYN Nickname"]);
});
