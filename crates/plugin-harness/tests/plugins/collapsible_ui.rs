use std::time::Duration;

use phoenix_runtime::{
   Look,
   MountSlot,
   PageEvent,
   Tweak,
};
use plugin_harness::{
   App,
   scenario,
};

/// Marks the ids of pages wasm plugins open.
const OWNED: u64 = 1 << 63;

const PANELS: [&str; 5] = [
   "Guild Bar",
   "Channel List",
   "Members List",
   "Message Buttons",
   "User Area",
];

/// Closes the open menu, as a click beside it does.
fn dismiss(app: &App) {
   for id in 1..200 {
      phoenix_runtime::wasm_page_event(OWNED | id, PageEvent::Dismissed);
   }
   app.elapse(Duration::ZERO);
}

fn open(app: &App) {
   app.button(MountSlot::HeaderActions).press();
}

fn click(app: &App, panel: &str) {
   app.page().click_checkbox(panel);
}

/// The panels unticked in the open menu.
fn collapsed(app: &App) -> Vec<String> {
   app.page()
      .checkboxes()
      .into_iter()
      .filter(|(_, shown)| !shown)
      .map(|(panel, _)| panel.to_owned())
      .collect()
}

/// The element rules in effect, `""` for none.
fn rules(app: &App) -> String {
   match &app.looks()[..] {
      [] => String::new(),
      [Look::ElementRules(css)] => css.clone(),
      looks => panic!("one set of rules at most, not {looks:?}"),
   }
}

scenario!(opens_its_menu_from_the_header, |app| {
   let button = app.button(MountSlot::HeaderActions);
   assert_eq!(button.label(), "Collapsible UI");
   assert_eq!(app.tweaks(), []);

   button.press();
   assert_eq!(app.page().title(), "", "a menu under the button, not the dialog");
   assert_eq!(app.page().checkboxes(), PANELS.map(|panel| (panel, true)));
   assert_eq!(app.tweaks(), []);
   assert_eq!(rules(app), "");
});

scenario!(collapses_the_channel_list_and_brings_it_back, |app| {
   open(app);

   click(app, "Channel List");
   assert_eq!(app.tweaks(), [Tweak::CollapseChannels]);
   assert_eq!(collapsed(app), ["Channel List"]);
   assert_eq!(rules(app), "", "the tweak does it alone");

   click(app, "Channel List");
   assert_eq!(app.tweaks(), []);
   assert!(collapsed(app).is_empty());
});

scenario!(collapses_the_other_panels_with_element_rules, |app| {
   open(app);
   for (panel, element) in [
      ("Guild Bar", "#rail-nav { display: none; }"),
      ("Guild Bar", "#app-body > node:width(72dpx) { width: 0; }"),
      ("Members List", "#side-panel-members, #member-list-aside { display: none; }"),
      ("Message Buttons", "#composer-scroller #emoji-tooltip"),
      ("User Area", "#user-panels-host { display: none; }"),
   ] {
      click(app, panel);
      assert_eq!(collapsed(app), [panel]);
      assert!(rules(app).contains(element), "{panel}: {}", rules(app));
      assert_eq!(app.tweaks(), [], "{panel}");

      click(app, panel);
      assert_eq!(rules(app), "", "{panel}");
   }
});

scenario!(collapses_panels_together, |app| {
   open(app);
   for panel in PANELS {
      click(app, panel);
   }
   assert_eq!(collapsed(app), PANELS);
   assert_eq!(app.tweaks(), [Tweak::CollapseChannels]);
   for element in ["#rail-nav", "#side-panel-members", "#composer-scroller", "#user-panels-host"] {
      assert!(rules(app).contains(element), "{element}");
   }

   click(app, "Members List");
   assert!(!rules(app).contains("#side-panel-members"));
   assert!(rules(app).contains("#rail-nav"));
});

scenario!(the_user_area_narrows_with_the_guild_bar, |app| {
   const NARROWED: &str = "#user-panels-host { padding-right: 72px; }";
   open(app);
   click(app, "Guild Bar");
   assert!(rules(app).contains(NARROWED));

   click(app, "Channel List");
   assert!(!rules(app).contains(NARROWED), "it is narrow over a collapsed channel list");

   click(app, "Channel List");
   assert!(rules(app).contains(NARROWED));
});

scenario!(keeps_panels_collapsed_after_a_restart, |app| {
   open(app);
   click(app, "Channel List");
   click(app, "Members List");
   let before = rules(app);

   app.restart();
   assert_eq!(app.tweaks(), [Tweak::CollapseChannels]);
   assert_eq!(rules(app), before);

   open(app);
   assert_eq!(collapsed(app), ["Channel List", "Members List"]);
   click(app, "Channel List");
   click(app, "Members List");

   app.restart();
   assert_eq!(app.tweaks(), []);
   assert_eq!(rules(app), "");
});

scenario!(opens_again_after_it_was_closed, |app| {
   open(app);
   let closed = app.page();
   dismiss(app);
   closed.click_checkbox("Channel List");
   assert_eq!(app.tweaks(), []);

   open(app);
   click(app, "Channel List");
   assert_eq!(app.tweaks(), [Tweak::CollapseChannels]);
});

scenario!(lets_go_of_everything_when_turned_off, |app| {
   open(app);
   click(app, "Channel List");
   click(app, "User Area");

   app.turn(false);
   assert_eq!(app.tweaks(), []);
   assert_eq!(rules(app), "");

   app.turn(true);
   assert_eq!(app.tweaks(), [Tweak::CollapseChannels]);
   assert!(rules(app).contains("#user-panels-host"));
});

scenario!(a_second_press_replaces_the_open_menu, |app| {
   open(app);
   click(app, "Channel List");
   let replaced = app.page();

   open(app);
   assert_eq!(app.page().title(), "", "a menu under the button, not the dialog");
   assert_eq!(collapsed(app), ["Channel List"]);
   assert_eq!(app.tweaks(), [Tweak::CollapseChannels]);

   replaced.click_checkbox("Guild Bar");
   assert_eq!(rules(app), "", "the replaced menu is gone");

   click(app, "Channel List");
   assert_eq!(app.tweaks(), []);
});

scenario!(closing_the_menu_keeps_panels_collapsed, |app| {
   open(app);
   click(app, "Channel List");
   click(app, "Message Buttons");
   dismiss(app);
   assert_eq!(app.tweaks(), [Tweak::CollapseChannels]);
   assert!(rules(app).contains("#composer-scroller"));

   app.restart();
   assert_eq!(app.tweaks(), [Tweak::CollapseChannels]);
   assert!(rules(app).contains("#composer-scroller"));
});
