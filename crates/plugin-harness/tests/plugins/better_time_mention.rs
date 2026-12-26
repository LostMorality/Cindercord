use phoenix_runtime::Surface;
use plugin_harness::{
   App,
   Host,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// Starts the plugin on a client whose `@time` list asks for rows.
fn start(app: &App) {
   app.offers(Surface::Composer);
   app.turn(false);
   app.turn(true);
}

/// The timestamp formats listed for `query`, `-` for a line between groups.
fn formats(app: &App, query: &str) -> String {
   let answer = app
      .composer_filter("time-mention", &json!({ "query": query }))
      .unwrap_or_else(|| json!({ "rows": [] }));
   let rows = answer["rows"].as_array().expect("the plugin answers rows");
   rows
      .iter()
      .map(|row| {
         if row["line"] == Value::Bool(true) {
            return '-';
         }
         let mention = row["insert"].as_str().expect("a row types something");
         assert!(
            mention.starts_with("<t:") && mention.ends_with('>'),
            "{mention}"
         );
         mention.as_bytes()[mention.len() - 2].into()
      })
      .collect()
}

scenario!(lists_durations_and_zoned_times_under_at_time, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   start(app);

   assert_eq!(formats(app, "24m"), "sfFR");
   assert_eq!(formats(app, "90 secs"), "SfFR");
   assert!(["t-sfFR", "t-sfFR-sfFR"].contains(&formats(app, "UTC 02:45").as_str()));
   assert_eq!(formats(app, "tomorrow at noon"), "");
});
