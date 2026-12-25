use phoenix_runtime::CommandOutcome;
use plugin_harness::scenario;

scenario!(gives_an_upload_seven_random_characters, |app| {
   let names = app.upload(&["holiday-in-rome.png"]);

   let [name] = &names[..] else {
      panic!("one file went up as {names:?}");
   };
   let stem = name.strip_suffix(".png").expect("the extension stays");
   assert_eq!(stem.len(), 7);
   assert!(
      stem
         .bytes()
         .all(|byte| b"0123456789bdfhjkmnpqrstvwxz".contains(&byte))
   );
});

scenario!(gives_every_upload_the_set_name, |app| {
   app.setting("method").pick("consistent");
   app.setting("consistent").text("up_image");

   assert_eq!(app.upload(&["holiday-in-rome.png", "notes.txt"]), [
      "up_image.png",
      "up_image.txt"
   ]);
});

scenario!(leaves_names_alone_unless_it_anonymises_by_default, |app| {
   app.setting("anonymiseByDefault").switch(false);

   assert_eq!(
      app.upload(&["holiday-in-rome.png"]),
      ["holiday-in-rome.png"]
   );
});

scenario!(toggles_the_spoiler_mark_with_its_command, |app| {
   app.setting("method").pick("consistent");
   assert_eq!(app.upload(&["SPOILER_a.png", "a.png"]), [
      "SPOILER_image.png",
      "image.png"
   ]);

   assert_eq!(app.command("spoiler", ""), CommandOutcome::Nothing);
   assert_eq!(app.upload(&["a.png"]), ["SPOILER_image.png"]);

   assert_eq!(app.command("spoiler", ""), CommandOutcome::Nothing);
   assert_eq!(app.upload(&["a.png"]), ["image.png"]);
   assert_eq!(app.toasts(), ["Spoiler enabled!", "Spoiler disabled!"]);
});

scenario!(names_files_by_the_date_in_its_format, |app| {
   app.setting("method").pick("date");

   let names = app.upload(&["a.png"]);

   let shape = names[0].replace(|letter: char| letter.is_ascii_digit(), "0");
   assert_eq!(shape, "0000-00-00_00-00-00-000.png");

   app.setting("dateFormat").text("");
   let names = app.upload(&["a.png"]);
   assert!(
      names[0]
         .strip_suffix(".png")
         .is_some_and(|stem| stem.parse::<u64>().is_ok()),
      "{names:?} is a time without a format"
   );
});

scenario!(keeps_the_random_name_between_1_and_32_long, |app| {
   let length = || app.upload(&["notes"]).concat().len();

   app.setting("randomisedLength").number(4.0);
   assert_eq!(length(), 4);

   app.setting("randomisedLength").number(0.0);
   assert_eq!(length(), 1);

   app.setting("randomisedLength").number(100.0);
   assert_eq!(length(), 32);
});

scenario!(keeps_a_tar_ending_whole, |app| {
   app.setting("method").pick("consistent");

   assert_eq!(app.upload(&["backup.TAR.gz"]), ["image.TAR.gz"]);
});

scenario!(drops_an_ending_that_is_no_file_type, |app| {
   app.setting("method").pick("consistent");

   assert_eq!(
      app.upload(&["README", ".bashrc", "notes.my-ext", "a.abcdefghijklmnopq"]),
      ["image"; 4]
   );
});

scenario!(strips_characters_an_upload_key_cannot_hold, |app| {
   app.setting("method").pick("consistent");
   app.setting("consistent").text("my/pre fix.holiday photo!");
   assert_eq!(app.upload(&["a.png"]), ["myprefixholidayphoto.png"]);

   app.setting("consistent").text("!!!");
   assert_eq!(app.upload(&["a.png"]), ["image.png"]);
});

scenario!(names_files_by_a_time_that_never_repeats, |app| {
   app.setting("method").pick("timestamp");

   let names = app.upload(&["a.png", "b.png"]);

   let times = names
      .iter()
      .map(|name| {
         name
            .strip_suffix(".png")
            .and_then(|stem| stem.parse::<u64>().ok())
            .unwrap_or_else(|| panic!("{name} is a time and the extension"))
      })
      .collect::<Vec<u64>>();
   assert!(times[0] < times[1], "{names:?}");
});
