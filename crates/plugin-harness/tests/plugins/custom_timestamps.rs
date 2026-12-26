use phoenix_runtime::{
   Look,
   timestamps::Timestamps,
};
use plugin_harness::{
   App,
   scenario,
};

/// 2025-12-06 05:46:40 UTC, a Saturday.
const SENT: i64 = 1_765_000_000;
const DAY: i64 = 86_400;

fn formats(app: &App) -> Timestamps {
   let looks = app.looks();
   let [Look::Timestamps(formats)] = &looks[..] else {
      panic!("one set of formats is on, not {looks:?}");
   };
   formats.clone()
}

/// The header over a message sent at [`SENT`] and read `days` later, in UTC.
fn header(app: &App, days: i64) -> Option<String> {
   formats(app).header(SENT, SENT + days * DAY, |_| 0)
}

scenario!(writes_the_originals_formats_until_one_is_picked, |app| {
   assert_eq!(header(app, 0).as_deref(), Some("Today at 05:46:40"));
   assert_eq!(header(app, 1).as_deref(), Some("Yesterday at 05:46:40"));
   assert_eq!(header(app, 2).as_deref(), Some("Sat 06.12.2025 05:46:40"));
   assert_eq!(
      formats(app).tooltip(SENT, SENT + 4 * 3600, |_| 0).as_deref(),
      Some("Saturday, December 6, 2025 5:46 AM \u{2022} 4 hours ago")
   );
});

scenario!(takes_a_new_format_in_place_of_the_last, |app| {
   app.setting("older").text("YYYY-MM-DD HH:mm");

   assert_eq!(header(app, 7).as_deref(), Some("2025-12-06 05:46"));
   assert_eq!(header(app, 0).as_deref(), Some("Today at 05:46:40"));
});

scenario!(gives_the_last_week_a_format_of_its_own, |app| {
   app.setting("last_week").text("dddd");

   assert_eq!(header(app, 1).as_deref(), Some("Yesterday at 05:46:40"));
   assert_eq!(header(app, 2).as_deref(), Some("Saturday"));
   assert_eq!(header(app, 6).as_deref(), Some("Saturday"));
   assert_eq!(header(app, 7).as_deref(), Some("Sat 06.12.2025 05:46:40"));
});

scenario!(writes_the_default_where_a_format_is_empty, |app| {
   app.setting("same_day").text("HH:mm");
   assert_eq!(header(app, 0).as_deref(), Some("05:46"));
   app.setting("same_day").text("");
   assert_eq!(header(app, 0).as_deref(), Some("Today at 05:46:40"));

   app.setting("cozyFormat").text("");
   assert_eq!(header(app, 1).as_deref(), Some("Yesterday at 05:46:40"));
});

scenario!(
   puts_the_calendar_format_where_the_cozy_one_names_it,
   |app| {
      app.setting("cozyFormat").text("[on] [calendar], LT");
      app.setting("same_day").text("dddd");
      assert_eq!(header(app, 0).as_deref(), Some("on Saturday, 5:46 AM"));

      app.setting("cozyFormat").text("LTS");
      assert_eq!(header(app, 0).as_deref(), Some("5:46:40 AM"));
      assert_eq!(header(app, 2).as_deref(), Some("5:46:40 AM"));
   }
);

scenario!(says_why_a_format_is_refused, |app| {
   app.setting("same_day").text("[Today at HH:mm");

   assert!(app.looks().is_empty());
   assert!(
      app.toasts()
         .last()
         .is_some_and(|text| text.contains("unclosed ["))
   );
   app.setting("same_day").text("HH:mm");
   assert_eq!(header(app, 0).as_deref(), Some("05:46"));
});
