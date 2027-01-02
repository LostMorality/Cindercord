use std::time::Duration;

use phoenix_runtime::Decoration;
use plugin_harness::{
   App,
   Event,
   Message,
   Surface,
   User,
   scenario,
};
use serde_json::json;

#[path = "../../../../plugins/timezones/src/clock.rs"]
mod clock;
#[expect(dead_code, reason = "the plugin uses the rest")]
#[path = "../../../../plugins/timezones/src/seen.rs"]
mod seen;
#[path = "../../../../plugins/timezones/src/zones.rs"]
mod zones;

const LIST: &str = "https://timezone.creations.works/list";
/// 2025-12-25 20:04 UTC.
const WINTER: u64 = 1_766_693_040_000;
/// 2025-07-01 00:00 UTC.
const SUMMER: u64 = 1_751_328_000_000;

/// A message sent at `ms` since 1970.
const fn at(ms: u64) -> u64 {
   (ms - 1_420_070_400_000) << 22
}

fn press(app: &App, label: &str) {
   let page = app.page();
   let at = page
      .buttons()
      .iter()
      .position(|text| *text == label)
      .unwrap_or_else(|| panic!("no {label} among {:?}", page.buttons()));
   page.press(at);
}

/// Sets the time zone of `user` as their menu does.
fn set(app: &App, user: User, zone: &str) {
   let rows = app.user_actions();
   assert_eq!(rows[0].label(), "Set Local Timezone");
   rows[0].press(user);
   assert_eq!(app.page().title(), "Timezones");
   assert_eq!(app.page().buttons(), ["Delete Timezone", "Save"]);
   app.page().pick(0, zone);
   press(app, "Save");
}

/// The time beside message `id`.
fn shown(app: &App, id: u64) -> Option<String> {
   app.decorations(Decoration::MessageMark, id)
      .into_iter()
      .flat_map(|drawn| drawn.pieces)
      .map(|piece| piece.text)
      .next()
}

scenario!(a_message_shows_the_time_of_its_author, |app| {
   app.setting("showLocalTimezone").switch(true);
   let friend = app.user();
   let message = Message::new(at(WINTER)).in_channel(500).by(friend.id());
   app.draw_message(&message);
   assert_eq!(shown(app, at(WINTER)), None);
   set(app, friend, "America/New_York");
   assert_eq!(shown(app, at(WINTER)).as_deref(), Some("(3:04 PM EST)"));
   app.setting("twentyFourHourFormat").switch(true);
   assert_eq!(shown(app, at(WINTER)).as_deref(), Some("(15:04 EST)"));
   app.setting("showTimezoneInfo").switch(false);
   assert_eq!(shown(app, at(WINTER)).as_deref(), Some("(15:04)"));
   app.setting("showMessageHeaderTime").switch(false);
   assert_eq!(shown(app, at(WINTER)), None);
});

scenario!(the_time_sits_after_the_messages_own, |app| {
   app.setting("showLocalTimezone").switch(true);
   let friend = app.user();
   app.draw_message(&Message::new(at(WINTER)).in_channel(500).by(friend.id()));
   set(app, friend, "America/New_York");
   let drawn = app.decorations(Decoration::MessageMark, at(WINTER));
   assert!(drawn[0].detail.after_time);
   let tooltip = drawn[0].pieces[0].detail.tooltip.as_deref();
   assert!(
      tooltip.is_some_and(|tooltip| tooltip.contains("2025") || tooltip.contains("2026")),
      "{tooltip:?}"
   );
});

scenario!(my_own_time_zone_is_slanted_and_dimmed, |app| {
   let friend = app.user();
   app.draw_message(&Message::new(at(WINTER)).in_channel(500).by(friend.id()));
   set(app, friend, "America/New_York");
   for drawn in app.decorations(Decoration::MessageMark, at(WINTER)) {
      let piece = &drawn.pieces[0];
      let own = piece.text == "(local)";
      assert_eq!(piece.detail.italic, own);
      assert_eq!(piece.detail.opacity, own.then_some(70));
   }
});

scenario!(only_the_first_of_a_group_shows_a_time, |app| {
   app.setting("showLocalTimezone").switch(true);
   let friend = app.user();
   set(app, friend, "Asia/Tokyo");
   let ids = [WINTER, WINTER + 60_000, WINTER + 3_600_000].map(at);
   let times = ids.map(|id| {
      app.draw_message(&Message::new(id).in_channel(500).by(friend.id()));
      shown(app, id)
   });
   assert_eq!(times[0].as_deref(), Some("(5:04 AM GMT+9)"));
   assert_eq!(times[1], None);
   assert_eq!(times[2].as_deref(), Some("(6:04 AM GMT+9)"));
});

scenario!(what_follows_a_deleted_message_starts_the_group, |app| {
   app.setting("showLocalTimezone").switch(true);
   let friend = app.user();
   set(app, friend, "Asia/Tokyo");
   let messages =
      [WINTER, WINTER + 60_000].map(|ms| Message::new(at(ms)).in_channel(500).by(friend.id()));
   app.draw_message(&messages[0]);
   assert!(shown(app, at(WINTER)).is_some());
   app.draw_message(&messages[1]);
   assert_eq!(shown(app, at(WINTER + 60_000)), None);
   app.gateway_json(
      Event::MessageDelete,
      &format!(r#"{{"id":"{}","channel_id":"500"}}"#, at(WINTER)),
   );
   assert_eq!(
      shown(app, at(WINTER + 60_000)).as_deref(),
      Some("(5:05 AM GMT+9)")
   );
});

scenario!(a_failed_sign_in_sets_nothing, |app| {
   app.setting("setDatabaseTimezone").press();
   press(app, "Save");
   assert_eq!(app.toasts().len(), 1);
   assert!(app.requests().is_empty());
   assert!(app.fetched().iter().all(|url| url == LIST));
});

scenario!(the_database_comes_before_the_local_one, |app| {
   app.setting("showLocalTimezone").switch(true);
   let friend = app.user();
   app.draw_message(&Message::new(at(WINTER)).in_channel(500).by(friend.id()));
   set(app, friend, "America/New_York");
   app.web(
      LIST,
      200,
      &json!({ friend.id().to_string(): { "timezone": "Asia/Kolkata" } }),
   );
   app.setting("refreshDatabaseTimezones").press();
   assert_eq!(app.toasts(), ["Timezones refreshed successfully!"]);
   assert_eq!(
      shown(app, at(WINTER)).as_deref(),
      Some("(1:34 AM GMT+5:30)")
   );
   app.setting("preferDatabaseOverLocal").switch(false);
   assert_eq!(shown(app, at(WINTER)).as_deref(), Some("(3:04 PM EST)"));
   assert!(app.requests().is_empty());
});

scenario!(a_local_timezone_stays_and_can_be_deleted, |app| {
   app.setting("showLocalTimezone").switch(true);
   let friend = app.user();
   set(app, friend, "Europe/London");
   app.restart();
   app.draw_message(&Message::new(at(SUMMER)).in_channel(500).by(friend.id()));
   assert_eq!(shown(app, at(SUMMER)).as_deref(), Some("(1:00 AM GMT+1)"));
   app.user_actions()[0].press(friend);
   press(app, "Delete Timezone");
   assert_eq!(shown(app, at(SUMMER)), None);
});

scenario!(my_messages_can_show_the_time_of_who_i_write_to, |app| {
   app.setting("showLocalTimezone").switch(true);
   let friend = app.user();
   let dm = app.dm_with(friend);
   app.restart();
   set(app, friend, "Asia/Tokyo");
   app.draw_message(&Message::new(at(WINTER)).in_channel(dm.id()).by(app.me()));
   assert_eq!(shown(app, at(WINTER)), None);
   app.setting("recipientTimezoneInDms").switch(true);
   assert_eq!(shown(app, at(WINTER)).as_deref(), Some("(5:04 AM GMT+9)"));
});

scenario!(
   a_click_on_the_first_question_opens_the_dialog,
   offers = Surface::Notices,
   |app| {
      app.wait_until("it asks", |app| !app.notices().is_empty());
      app.press_notice(&app.notices()[0]);
      assert_eq!(app.page().buttons(), ["Save"]);
      app.restart();
      app.elapse(Duration::from_millis(500));
      assert!(app.notices().is_empty(), "it asks once");
   }
);

scenario!(it_only_asks_where_a_click_can_answer, |app| {
   app.elapse(Duration::from_millis(500));
   assert!(app.banners().is_empty());
   app.offers(Surface::Notices);
   app.restart();
   app.wait_until("it asks", |app| !app.notices().is_empty());
});

scenario!(the_database_button_opens_the_dialog, |app| {
   app.setting("setDatabaseTimezone").press();
   assert_eq!(app.page().buttons(), ["Save"]);
});

#[test]
fn the_greatest_id_is_drawn_like_any_other() {
   let mut drawn = seen::Drawn::default();
   assert_eq!(drawn.add(1, u64::MAX, 7, false), None);
   assert_eq!(drawn.add(1, u64::MAX - 1, 7, false), Some(u64::MAX));
   assert_eq!(drawn.add(1, u64::MAX, 7, false), None);
   assert!(drawn.grouped(1, u64::MAX));
}

#[test]
fn times_read_as_the_original_writes_them() {
   assert_eq!(
      clock::long(WINTER, -300, false),
      "Thursday, December 25, 2025 at 3:04 PM"
   );
   assert_eq!(
      clock::long(WINTER, 330, true),
      "Friday, December 26, 2025 at 01:34"
   );
   assert_eq!(clock::short(SUMMER, 0, false), "12:00 AM");
   assert_eq!(
      clock::long(1_709_164_800_000, 0, true),
      "Thursday, February 29, 2024 at 00:00"
   );
}

#[test]
fn zones_follow_daylight_saving_time() {
   let york = zones::find("America/New_York").expect("a zone");
   assert_eq!(york.at(WINTER), (-300, "EST"));
   assert_eq!(york.at(SUMMER), (-240, "EDT"));
   assert_eq!(zones::find("UTC").expect("a zone").at(SUMMER), (0, "UTC"));
   assert!(zones::find("Nowhere/Else").is_none());
   assert_eq!(zones::listed().len(), 418);
   assert!(york.same(zones::find("US/Eastern").expect("a zone")));
   assert!(!york.same(zones::find("America/Chicago").expect("a zone")));
}

#[test]
fn a_clock_tells_its_zone() {
   for name in [
      "America/New_York",
      "Europe/London",
      "Asia/Tokyo",
      "Asia/Calcutta",
   ] {
      let zone = zones::find(name).expect("a zone");
      assert_eq!(
         zones::of_clock(WINTER, |at| Some(zone.at(at).0)),
         Some(name)
      );
   }
   assert_eq!(zones::of_clock(WINTER, |_| Some(7)), None);
}
