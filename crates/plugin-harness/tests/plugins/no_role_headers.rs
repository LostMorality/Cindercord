use phoenix_runtime::Look;
use plugin_harness::scenario;

scenario!(hides_the_headers_until_it_is_turned_off, |app| {
   let looks = app.looks();
   let [Look::ElementRules(css)] = &looks[..] else {
      panic!("one set of element rules is on, not {looks:?}");
   };
   assert!(css.contains("#member-list"), "{css}");
   assert!(css.contains("display: none"), "{css}");

   app.turn(false);
   assert!(app.looks().is_empty());
   app.turn(true);
   assert_eq!(app.looks().len(), 1);
});
