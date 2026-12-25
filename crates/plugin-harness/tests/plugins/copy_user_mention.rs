use plugin_harness::scenario;

scenario!(copies_the_mention_from_the_person_menu, |app| {
   let rows = app.user_actions();
   let [row] = rows.as_slice() else {
      panic!("{} user menu rows", rows.len());
   };
   assert_eq!(row.label(), "Copy User Mention");
   let user = app.user();
   row.press(user);
   assert_eq!(app.copied(), [format!("<@{}>", user.id())]);
   assert!(app.toasts().is_empty(), "the original shows no toast");
});

scenario!(each_press_copies_the_person_the_menu_is_on, |app| {
   let row = app.user_action();
   let (one, other) = (app.user(), app.user());
   row.press(one);
   row.press(other);
   assert_eq!(app.copied(), [
      format!("<@{}>", one.id()),
      format!("<@{}>", other.id()),
   ]);
});

scenario!(a_restart_leaves_one_row, |app| {
   app.restart();
   assert_eq!(app.user_actions().len(), 1);
});
