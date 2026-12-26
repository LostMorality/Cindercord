use phoenix_runtime::Decoration;
use plugin_harness::{
   App,
   Event,
   Host,
   scenario,
};

fn tooltip(app: &App, server: u64) -> Vec<String> {
   app.decorations(Decoration::ServerTooltip, server)
      .iter()
      .map(|drawn| drawn.text())
      .collect()
}

scenario!(draws_who_is_online_and_how_many_members, |app| {
   let server = app.server().population(12_345, 678);
   let empty = app.server();

   assert_eq!(tooltip(app, server.id()), ["678  12,345"]);
   assert_eq!(tooltip(app, empty.id()), ["0  0"]);
});

scenario!(groups_digits_the_way_the_language_does, |app| {
   app.language("de");
   let server = app.server().population(12_345, 678);

   assert_eq!(tooltip(app, server.id()), ["678  12.345"]);
});

scenario!(groups_digits_by_language_without_its_region, |app| {
   app.language("pt-BR");
   let server = app.server().population(12_345, 678);

   assert_eq!(tooltip(app, server.id()), ["678  12.345"]);
});

scenario!(keeps_the_counts_it_read_for_five_minutes, |app| {
   let server = app.server().population(12_345, 678);
   assert_eq!(tooltip(app, server.id()), ["678  12,345"]);

   let recounted = server.population(99_999, 999);

   assert_eq!(tooltip(app, recounted.id()), ["678  12,345"]);
});

scenario!(counts_over_the_member_list, |app| {
   let server = app.server().population(12_345, 678);
   let channel = server.channel().open();
   let row = |channel: u64| {
      app.decorations(Decoration::MemberListTop, channel)
         .iter()
         .map(|drawn| drawn.text())
         .collect::<Vec<_>>()
   };
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   assert_eq!(row(channel.id()), ["67812,345"]);

   app.gateway_json(
      Event::GuildMemberListUpdate,
      &format!(
         r#"{{"guild_id":"{}","id":"everyone","member_count":12346,"groups":[{{"id":"online","count":600}},{{"id":"offline","count":99}}],"ops":[]}}"#,
         server.id()
      ),
   );
   assert_eq!(row(channel.id()), ["60012,346"]);
   let tips = app
      .decorations(Decoration::MemberListTop, channel.id())
      .iter()
      .flat_map(|drawn| &drawn.pieces)
      .filter_map(|piece| piece.detail.tooltip.clone())
      .collect::<Vec<_>>();
   assert_eq!(tips, ["600 online in this channel", "12,346 total server members"]);

   app.setting("memberList").switch(false);
   assert!(row(channel.id()).is_empty());
});
