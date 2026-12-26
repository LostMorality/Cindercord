use std::time::Duration;

use phoenix_runtime::{
   Look,
   Surface,
};
use plugin_harness::{
   App,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const SEARCH: &str = "https://fonts.google.com/$rpc/fonts.fe.catalog.actions.metadata.MetadataService/FontSearch";
const PANGRAM: &str = "The quick brown fox jumps over the lazy dog";

/// A font as Google's search lists it.
fn font(family: &str, authors: &[&str]) -> Value {
   json!(["id", [
      family,
      family,
      authors,
      1,
      0,
      0,
      [[[["ital", 0], ["wght", 100, 900]]]]
   ]])
}

fn answer(app: &App, fonts: &[Value]) {
   app.web(SEARCH, 200, &json!([["id"], fonts]));
}

/// The main and code fonts that are on. The harness has Inter, Inter Display
/// and JetBrains Mono installed.
fn fonts(app: &App) -> Option<(String, String)> {
   match &app.looks()[..] {
      [] => None,
      [Look::Fonts { main, mono }] => Some((main.clone(), mono.clone())),
      looks => panic!("more than one pair of fonts is on: {looks:?}"),
   }
}

fn both(main: &str, mono: &str) -> Option<(String, String)> {
   Some((main.to_owned(), mono.to_owned()))
}

/// What was asked of other sites, past the fonts the results are shown in.
fn fetched(app: &App) -> Vec<String> {
   let mut fetched = app.fetched();
   fetched.retain(|url| !url.contains(":wght@400;700&"));
   fetched
}

/// Types `query` and lets the wait after the last key pass.
fn type_query(app: &App, query: &str) {
   app.page().type_text(0, query);
   app.elapse(Duration::from_millis(600));
}

/// Opens the search and types `query`.
fn search(app: &App, query: &str) {
   app.setting("fontSearch").press();
   type_query(app, query);
}

scenario!(lists_what_google_fonts_finds, |app| {
   answer(app, &[
      font("Inter", &["Rasmus Andersson"]),
      font("Roboto", &["Christian Robertson", "Paratype"]),
      font("Nobody", &[]),
   ]);

   app.setting("fontSearch").press();
   assert_eq!(app.page().title(), "Search Google Fonts");
   assert_eq!(app.page().texts(), ["Click on any font to apply it."]);
   type_query(app, "a \"font\"\\");

   assert_eq!(app.page().texts(), [
      "Click on any font to apply it.",
      "Inter",
      PANGRAM,
      "by Rasmus Andersson",
      "Roboto",
      PANGRAM,
      "by Christian Robertson, Paratype",
      "Nobody",
      PANGRAM,
   ]);
   assert_eq!(fetched(app), [SEARCH]);
});

scenario!(applies_the_font_pressed_and_resets_it, |app| {
   answer(app, &[font("Roboto", &[]), font("Inter", &[])]);
   assert_eq!(fonts(app), None);
   search(app, "inter");

   app.page().press_box(1);

   assert_eq!(fonts(app), both("Inter", ""));
   assert_eq!(app.page().texts()[1..3], ["Current font:", "Inter"]);
   assert_eq!(app.page().buttons(), ["Reset Font"]);

   app.page().press(0);

   assert_eq!(fonts(app), None);
   assert!(app.page().buttons().is_empty());
   assert!(!app.page().texts().contains(&"Current font:"));
});

scenario!(applies_the_font_to_code_blocks_when_asked, |app| {
   answer(app, &[font("Inter", &[])]);
   app.setting("applyOnCodeBlocks").switch(true);
   assert_eq!(fonts(app), None);
   search(app, "inter");

   app.page().press_box(0);
   assert_eq!(fonts(app), both("Inter", "Inter"));

   // Equicord reads the switch when a font is applied.
   app.setting("applyOnCodeBlocks").switch(false);
   assert_eq!(fonts(app), both("Inter", "Inter"));
   app.page().press_box(0);
   assert_eq!(fonts(app), both("Inter", ""));

   app.setting("applyOnCodeBlocks").switch(true);
   assert_eq!(fonts(app), both("Inter", ""));
   app.restart();
   assert_eq!(fonts(app), both("Inter", "Inter"));
});

scenario!(keeps_the_font_over_a_restart, |app| {
   answer(app, &[font("Inter", &[])]);
   search(app, "inter");
   app.page().press_box(0);

   app.turn(false);
   assert_eq!(fonts(app), None);
   app.turn(true);

   assert_eq!(fonts(app), both("Inter", ""));
   app.setting("fontSearch").press();
   assert_eq!(app.page().texts(), [
      "Click on any font to apply it.",
      "Current font:",
      "Inter",
   ]);
});

/// The style sheet Equicord imports for `query`, a family as a URL takes it.
fn sheet(query: &str) -> String {
   format!("https://fonts.googleapis.com/css2?family={query}:wght@300;400;500;600;700&display=swap")
}

/// Has Google Fonts serve `family` in two weights.
fn serve(app: &App, query: &str, family: &str) {
   let files = [300, 700].map(|weight| format!("https://fonts.gstatic.com/s/{query}/{weight}.ttf"));
   let css = files
      .iter()
      .map(|file| format!("@font-face {{\n  src: url({file}) format('truetype');\n}}\n"))
      .collect::<String>();
   app.web_bytes(&sheet(query), 200, css.as_bytes());
   for file in &files {
      app.web_bytes(file, 200, format!("font:{family}").as_bytes());
   }
}

scenario!(downloads_a_font_that_is_not_installed, |app| {
   answer(app, &[font("Open Sans", &[])]);
   serve(app, "Open%20Sans", "Open Sans");
   app.setting("applyOnCodeBlocks").switch(true);
   search(app, "open");
   app.page().press_box(0);

   assert_eq!(fonts(app), both("Open Sans", "Open Sans"));
   assert_eq!(fetched(app), [
      SEARCH.to_owned(),
      sheet("Open%20Sans"),
      "https://fonts.gstatic.com/s/Open%20Sans/300.ttf".to_owned(),
      "https://fonts.gstatic.com/s/Open%20Sans/700.ttf".to_owned(),
   ]);

   app.restart();
   assert_eq!(fonts(app), both("Open Sans", "Open Sans"), "it is back after a restart");
});

scenario!(takes_font_files_from_google_alone, |app| {
   answer(app, &[font("Roboto", &[])]);
   app.web_bytes(&sheet("Roboto"), 200, b"src: url(https://example.com/a.ttf)");
   app.web_bytes("https://example.com/a.ttf", 200, b"font:Roboto");
   search(app, "o");
   app.page().press_box(0);

   assert_eq!(fonts(app), None);
   assert_eq!(fetched(app).len(), 2);
});

scenario!(a_font_that_does_not_download_leaves_discords, |app| {
   answer(app, &[font("Inter", &[]), font("Roboto", &[])]);
   search(app, "o");
   app.page().press_box(0);

   app.page().press_box(1);

   assert_eq!(fonts(app), None);
   assert_eq!(app.page().texts()[1..3], ["Current font:", "Roboto"]);
});

scenario!(clears_the_list_with_the_text, |app| {
   answer(app, &[font("Inter", &[])]);
   search(app, "inter");
   assert!(app.page().texts().contains(&"Inter"));

   type_query(app, "");

   assert_eq!(app.page().texts(), ["Click on any font to apply it."]);
   assert_eq!(fetched(app).len(), 1);
});

scenario!(shows_nothing_when_google_answers_badly, |app| {
   app.web(SEARCH, 500, &"broken");
   search(app, "inter");
   assert_eq!(fetched(app), [SEARCH]);
   assert_eq!(app.page().texts(), ["Click on any font to apply it."]);
});

scenario!(shows_nothing_when_no_font_matches, |app| {
   app.web(SEARCH, 200, &json!([[]]));
   search(app, "zzzz");
   assert_eq!(fetched(app), [SEARCH]);
   assert_eq!(app.page().texts(), ["Click on any font to apply it."]);
});

scenario!(searches_once_after_the_last_key, |app| {
   answer(app, &[font("Inter", &[])]);
   app.setting("fontSearch").press();

   app.page().type_text(0, "i");
   app.page().type_text(0, "in");
   type_query(app, "int");

   assert_eq!(fetched(app), [SEARCH]);
   assert!(app.page().texts().contains(&"Inter"));
});

scenario!(opens_again_after_it_was_closed, |app| {
   answer(app, &[font("Inter", &[])]);
   search(app, "inter");
   assert!(app.page().texts().contains(&"Inter"));

   app.setting("fontSearch").press();
   assert_eq!(app.page().texts(), ["Click on any font to apply it."]);

   type_query(app, "inter");
   app.page().press_box(0);
   assert_eq!(fonts(app), both("Inter", ""));
});

scenario!(drops_a_search_its_page_closed_on, |app| {
   answer(app, &[font("Inter", &[])]);
   app.setting("fontSearch").press();
   app.page().type_text(0, "inter");

   app.setting("fontSearch").press();
   app.elapse(Duration::from_millis(600));

   assert!(fetched(app).is_empty());
   assert_eq!(app.page().texts(), ["Click on any font to apply it."]);
});

scenario!(keeps_the_list_when_a_font_has_odd_data, |app| {
   answer(app, &[
      json!(["id", ["Inter", null, null, 1, 0, 0, [[[]]]]]),
      font("Roboto", &[]),
   ]);
   search(app, "o");

   assert_eq!(app.page().texts(), [
      "Click on any font to apply it.",
      "",
      PANGRAM,
      "Roboto",
      PANGRAM,
   ]);
});

scenario!(searches_on_the_settings_page_in_the_fonts_found, |app| {
   app.offers(Surface::SettingsPages);
   app.restart();
   answer(app, &[font("Inter", &["Rasmus Andersson"]), font("Nobody", &[])]);
   let card = || app.settings_card(Some("fontSearch")).expect("the card");
   assert_eq!(card().texts(), ["Search Google Fonts", "Click on any font to apply it."]);

   card().type_text(0, "in");
   app.elapse(Duration::from_millis(600));
   let inter = "Inter".to_owned();
   assert_eq!(card().fonts(), [
      (inter.clone(), inter.clone()),
      (PANGRAM.to_owned(), inter.clone()),
   ]);

   card().press_box(0);
   assert_eq!(fonts(app), both("Inter", ""));
});
