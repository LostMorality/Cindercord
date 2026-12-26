use std::time::{
   SystemTime,
   UNIX_EPOCH,
};

use phoenix_runtime::MountSlot;
use plugin_harness::scenario;

scenario!(stamps_the_next_time_of_day, |app| {
   let sent = app.send("meet at `13:37`").expect("the message is sent");

   let at = sent
      .strip_prefix("meet at <t:")
      .and_then(|rest| rest.strip_suffix(":t>"))
      .and_then(|seconds| seconds.parse::<u64>().ok())
      .unwrap_or_else(|| panic!("no timestamp in {sent:?}"));
   let now = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .expect("the clock is past 1970")
      .as_secs();
   assert!(
      (now..=now + 86_400).contains(&at),
      "{at} is not within a day of {now}"
   );
});

scenario!(leaves_other_code_alone, |app| {
   assert_eq!(
      app.send("run `cargo build`").as_deref(),
      Some("run `cargo build`")
   );
});

scenario!(shows_every_format_of_the_picked_time, |app| {
   app.button(MountSlot::ComposerActions).press();
   app.page().type_text(0, "2/29/2028, 12:05 am");

   let page = app.page();
   let texts = page.markups();
   let picked = texts
      .iter()
      .find_map(|text| text.strip_prefix("<t:")?.strip_suffix(":f>"))
      .unwrap_or_else(|| panic!("no timestamp in {texts:?}"));
   for format in ["R", "t", "T", "d", "s", "S", "D", "f", "F"] {
      let shown = format!("<t:{picked}:{format}>");
      assert!(
         texts.contains(&shown.as_str()),
         "no {shown:?} in {texts:?}"
      );
   }
});
